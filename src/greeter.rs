//! The unprivileged login screen rendered directly by BubbleWM's DRM backend.

use std::{
    fs::File,
    io::{self, Write},
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::Path,
};

use anyhow::{Context, Result, anyhow, ensure};
use bubble_greeter::{
    GreeterAction, GreeterError, GreeterKey, GreeterModel, LocalUser,
    view::{Color, GreeterHitTarget, GreeterLayout, GreeterPalette, Rect, greeter_screen},
};
use smithay::{
    input::keyboard::{Keysym, ModifiersState},
    utils::{Logical, Point, Size},
};
use zeroize::{Zeroize, Zeroizing};

use crate::{
    config::{Config, SESSION_CONFIG},
    render::Pixmap,
    theme::{Rgb, SemanticColors},
    ui::{Canvas, Fonts, UiColor},
};

pub const GREETER_ACCOUNT: &str = "bubble-greeter";
const MAX_ACCOUNTS: usize = 6;
const MAX_PASSWORD_BYTES: usize = 1024;

pub fn accounts(names: &[String]) -> Result<Vec<LocalUser>> {
    ensure!(
        (1..=MAX_ACCOUNTS).contains(&names.len()),
        "configure between 1 and {MAX_ACCOUNTS} login accounts"
    );
    names
        .iter()
        .map(|name| {
            ensure!(
                name != "root" && name != GREETER_ACCOUNT,
                "the login account list contains a reserved account"
            );
            LocalUser::new(name, name).map_err(|error| anyhow!("invalid login account: {error:?}"))
        })
        .collect()
}

pub fn run(status: &str, names: &[String]) -> Result<()> {
    // This binary handles a password only as the unprivileged greeter.
    ensure!(
        unsafe { libc::geteuid() } != 0,
        "the greeter must run unprivileged"
    );
    // Prevent core dumps of the process that owns the password buffer.
    if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error()).context("cannot disable greeter core dumps");
    }
    let mut model = GreeterModel::new(accounts(names)?)
        .map_err(|error| anyhow!("invalid accounts: {error:?}"))?;
    match status {
        "ready" => {}
        "ended" => model.session_ended(),
        "failed" => {
            model.submit();
            model.authentication_failed(GreeterError::SessionStartFailed);
        }
        _ => anyhow::bail!("invalid greeter status"),
    }

    let mut config = Config::default();
    let system = Path::new(SESSION_CONFIG);
    if system.is_file() {
        match Config::load(Some(system)) {
            Ok(session) => {
                config.theme = session.theme;
                config.wallpaper = session.wallpaper;
            }
            Err(error) => tracing::warn!(%error, "cannot load the system theme for BubbleGreeter"),
        }
    }
    let greeter = Greeter {
        model,
        password_pipe: writable_pipe(libc::STDIN_FILENO)?,
        selection_pipe: writable_pipe(libc::STDOUT_FILENO)?,
        password: Zeroizing::new([0; MAX_PASSWORD_BYTES + 1]),
        password_len: 0,
        pixmap: None,
        outcome: None,
    };
    crate::drm::run_greeter(config, greeter)
}

fn writable_pipe(fd: libc::c_int) -> Result<File> {
    // SAFETY: fstat initializes the struct on success.
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe { libc::fstat(fd, stat.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error()).context("missing greeter pipe");
    }
    let stat = unsafe { stat.assume_init() };
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    ensure!(
        stat.st_mode & libc::S_IFMT == libc::S_IFIFO
            && flags >= 0
            && flags & libc::O_ACCMODE == libc::O_WRONLY,
        "the greeter requires private write-only pipes"
    );
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if copy < 0 {
        return Err(io::Error::last_os_error()).context("cannot own the greeter pipe");
    }
    // SAFETY: F_DUPFD_CLOEXEC returned a new, owned descriptor.
    Ok(File::from(unsafe { OwnedFd::from_raw_fd(copy) }))
}

pub(crate) struct Greeter {
    model: GreeterModel,
    password_pipe: File,
    selection_pipe: File,
    password: Zeroizing<[u8; MAX_PASSWORD_BYTES + 1]>,
    password_len: usize,
    pixmap: Option<Pixmap>,
    outcome: Option<io::Result<()>>,
}

impl Greeter {
    pub(crate) fn finished(&self) -> bool {
        self.outcome.is_some()
    }

    pub(crate) fn supervisor_disconnected(&self) -> bool {
        // On a pipe writer Linux reports POLLERR once the last reader
        // disappears, including while the screen is waiting for input.
        let mut pipe = libc::pollfd {
            fd: self.password_pipe.as_raw_fd(),
            events: 0,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut pipe, 1, 0) };
        ready > 0 && pipe.revents & libc::POLLERR != 0
    }

    pub(crate) fn take_outcome(&mut self) -> Option<io::Result<()>> {
        self.outcome.take()
    }

    pub(crate) fn key(&mut self, key: Keysym, modifiers: ModifiersState) {
        if self.finished() || modifiers.ctrl || modifiers.alt || modifiers.logo {
            return;
        }
        let selected = self.model.selected_index();
        match key {
            Keysym::Return | Keysym::KP_Enter => self.submit(),
            Keysym::Up => {
                self.model.handle_key(GreeterKey::Up);
            }
            Keysym::Down => {
                self.model.handle_key(GreeterKey::Down);
            }
            Keysym::Tab => {
                self.model.handle_key(GreeterKey::Tab);
            }
            Keysym::ISO_Left_Tab => {
                self.model.handle_key(GreeterKey::BackTab);
            }
            Keysym::Escape => self.clear_password(),
            Keysym::BackSpace if self.password_len != 0 => {
                let previous_end = self.password_len;
                self.password_len -= 1;
                while self.password_len > 0 && self.password[self.password_len] & 0xc0 == 0x80 {
                    self.password_len -= 1;
                }
                self.password[self.password_len..previous_end].zeroize();
            }
            _ => {
                if let Some(character) = key.key_char().filter(|character| !character.is_control())
                {
                    let end = self.password_len + character.len_utf8();
                    if end <= MAX_PASSWORD_BYTES {
                        character.encode_utf8(&mut self.password[self.password_len..end]);
                        self.password_len = end;
                    }
                }
            }
        }
        if selected != self.model.selected_index() {
            self.clear_password();
        }
        self.pixmap = None;
    }

    pub(crate) fn click(&mut self, point: Point<f64, Logical>, size: Size<i32, Logical>) {
        let layout = GreeterLayout::for_viewport(size.w.max(0) as u32, size.h.max(0) as u32);
        match layout.hit_test(point.x as u32, point.y as u32, self.model.users().len()) {
            Some(GreeterHitTarget::Account(index)) => {
                if self.model.selected_index() != Some(index) && self.model.select_user(index) {
                    self.clear_password();
                    self.pixmap = None;
                }
            }
            Some(GreeterHitTarget::Submit) => self.submit(),
            None => {}
        }
    }

    fn clear_password(&mut self) {
        self.password[..self.password_len].zeroize();
        self.password_len = 0;
    }

    fn submit(&mut self) {
        if self.password_len == 0 || self.finished() {
            return;
        }
        let GreeterAction::SubmitLogin { username } = self.model.submit() else {
            return;
        };

        // The bounded frame fits in an empty Linux pipe. Send the username
        // separately so the supervisor can forward the password pipe unread.
        self.password[self.password_len] = b'\n';
        let result = self
            .password_pipe
            .write_all(&self.password[..=self.password_len]);
        self.clear_password();
        self.outcome =
            Some(result.and_then(|()| self.selection_pipe.write_all(username.as_bytes())));
    }

    pub(crate) fn invalidate(&mut self) {
        self.pixmap = None;
    }

    pub(crate) fn pixmap(
        &mut self,
        fonts: &Fonts,
        size: Size<i32, Logical>,
        colors: Option<&SemanticColors>,
    ) -> Option<&Pixmap> {
        if self.pixmap.is_none() {
            self.pixmap = self.render(
                fonts,
                size,
                colors.map_or_else(GreeterPalette::default, greeter_palette),
            );
        }
        self.pixmap.as_ref()
    }

    fn render(
        &self,
        fonts: &Fonts,
        size: Size<i32, Logical>,
        palette: GreeterPalette,
    ) -> Option<Pixmap> {
        let mut canvas = Canvas::new(size.w, size.h)?;
        let screen = greeter_screen(&self.model, size.w as u32, size.h as u32, palette);
        let layout = screen.layout;
        let palette = screen.palette;
        let center = (layout.card.x + layout.card.width / 2) as i32;
        canvas.fill(ui_color(palette.backdrop));
        fill(&mut canvas, layout.card, 24, palette.surface);
        canvas.text_center(
            fonts,
            "BubbleWM",
            center,
            layout.header.y as i32 + 5,
            29.0,
            ui_color(palette.text_primary),
            true,
        );
        canvas.text_center(
            fonts,
            screen.subtitle,
            center,
            layout.header.y as i32 + 47,
            15.0,
            ui_color(palette.text_muted),
            false,
        );

        for account in &screen.accounts {
            let row = &account.row;
            let mut bounds = row.bounds;
            bounds.height = bounds.height.min(42);
            if row.selected {
                fill(&mut canvas, bounds, 10, palette.surface_selected);
            }
            canvas.text(
                fonts,
                &row.display_name,
                bounds.x as i32 + 14,
                bounds.y as i32 + 5,
                17.0,
                ui_color(palette.text_primary),
                false,
            );
        }

        fill(&mut canvas, layout.password, 9, palette.backdrop);
        let mask_len = self.password[..self.password_len]
            .iter()
            .filter(|byte| **byte & 0xc0 != 0x80)
            .count()
            .min(24);
        let mask = "•".repeat(mask_len);
        let (text, color) = if mask_len == 0 {
            ("Password", palette.text_muted)
        } else {
            (mask.as_str(), palette.text_primary)
        };
        canvas.text(
            fonts,
            text,
            layout.password.x as i32 + 14,
            layout.password.y as i32 + 12,
            17.0,
            ui_color(color),
            false,
        );
        canvas.text_center(
            fonts,
            screen.status.message,
            center,
            layout.status.y as i32 + 14,
            15.0,
            ui_color(screen.status.color),
            false,
        );

        let action = screen.action;
        let background = if mask_len == 0 {
            palette.surface_selected
        } else {
            action.background
        };
        fill(&mut canvas, action.bounds, 11, background);
        canvas.text_center(
            fonts,
            action.label,
            center,
            action.bounds.y as i32 + 13,
            17.0,
            ui_color(action.foreground),
            false,
        );
        Some(canvas.into_pixmap((0, 0)))
    }
}

fn fill(canvas: &mut Canvas, rect: Rect, radius: i32, color: Color) {
    canvas.fill_round_rect(
        rect.x as i32,
        rect.y as i32,
        rect.width as i32,
        rect.height as i32,
        radius,
        ui_color(color),
    );
}

fn ui_color(Color(r, g, b, a): Color) -> UiColor {
    UiColor::rgba(r, g, b, a)
}

fn greeter_palette(colors: &SemanticColors) -> GreeterPalette {
    let opaque = |Rgb { r, g, b }| Color(r, g, b, 255);
    GreeterPalette {
        backdrop: opaque(colors.background),
        surface: opaque(colors.surface_elevated),
        surface_selected: opaque(colors.primary_container),
        text_primary: opaque(colors.on_surface),
        text_muted: opaque(colors.on_surface_variant),
        accent: opaque(colors.primary),
        text_on_accent: opaque(colors.on_primary),
        success: opaque(colors.success),
        warning: opaque(colors.warning),
        danger: opaque(colors.error),
        disabled: opaque(colors.surface_overlay),
    }
}
