//! Scalable BubbleColor glyphs and badges shared by the native shell.

use crate::{
    config::Config,
    theme::{Rgb, ThemeDocument, contrast_ratio, manual_palette},
    ui::{Canvas, Fonts, UiColor},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Apps,
    Browser,
    Folder,
    Text,
    Terminal,
    Settings,
    Mail,
    Chat,
    Image,
    Camera,
    Music,
    Video,
    Game,
    Calculator,
    Code,
    Database,
    Shield,
    Archive,
    Calendar,
    Book,
    Chart,
    Science,
    Paint,
    Download,
    Cloud,
    Monitor,
    Network,
    Bluetooth,
    Lock,
    Help,
    Accessibility,
    Package,
    Minimize,
    Maximize,
    Restore,
    Close,
    Presentation,
    Pdf,
    Map,
    Weather,
    Clock,
    Contacts,
    Notes,
    Clipboard,
    Printer,
    Scissors,
    Microphone,
    Speaker,
    Headphones,
    Drives,
    Usb,
    Battery,
    Wifi,
    Search,
    Refresh,
    Power,
    Logout,
    Trash,
    Link,
    Eye,
    Star,
    Check,
    Warning,
    Window,
}

impl Glyph {
    pub const CATALOGUE: &[(Self, &str)] = &[
        (Self::Apps, "Applications"),
        (Self::Browser, "Navigateur"),
        (Self::Folder, "Dossier"),
        (Self::Text, "Document"),
        (Self::Terminal, "Terminal"),
        (Self::Settings, "Paramètres"),
        (Self::Mail, "Courrier"),
        (Self::Chat, "Messagerie"),
        (Self::Image, "Images"),
        (Self::Camera, "Caméra"),
        (Self::Music, "Musique"),
        (Self::Video, "Vidéo"),
        (Self::Game, "Jeux"),
        (Self::Calculator, "Calculatrice"),
        (Self::Code, "Développement"),
        (Self::Database, "Données"),
        (Self::Shield, "Sécurité"),
        (Self::Archive, "Archives"),
        (Self::Calendar, "Calendrier"),
        (Self::Book, "Lecture"),
        (Self::Chart, "Graphiques"),
        (Self::Science, "Science"),
        (Self::Paint, "Dessin"),
        (Self::Download, "Télécharger"),
        (Self::Cloud, "Nuage"),
        (Self::Monitor, "Écran"),
        (Self::Network, "Réseau"),
        (Self::Bluetooth, "Bluetooth"),
        (Self::Lock, "Verrouillage"),
        (Self::Help, "Aide"),
        (Self::Accessibility, "Accessibilité"),
        (Self::Package, "Logiciels"),
        (Self::Minimize, "Réduire"),
        (Self::Maximize, "Agrandir"),
        (Self::Restore, "Restaurer"),
        (Self::Close, "Fermer"),
        (Self::Presentation, "Présentation"),
        (Self::Pdf, "PDF"),
        (Self::Map, "Cartes"),
        (Self::Weather, "Météo"),
        (Self::Clock, "Horloge"),
        (Self::Contacts, "Contacts"),
        (Self::Notes, "Notes"),
        (Self::Clipboard, "Presse-papiers"),
        (Self::Printer, "Impression"),
        (Self::Scissors, "Découpage"),
        (Self::Microphone, "Microphone"),
        (Self::Speaker, "Haut-parleur"),
        (Self::Headphones, "Casque"),
        (Self::Drives, "Disques"),
        (Self::Usb, "USB"),
        (Self::Battery, "Batterie"),
        (Self::Wifi, "Wi-Fi"),
        (Self::Search, "Recherche"),
        (Self::Refresh, "Actualiser"),
        (Self::Power, "Alimentation"),
        (Self::Logout, "Déconnexion"),
        (Self::Trash, "Corbeille"),
        (Self::Link, "Lien"),
        (Self::Eye, "Visibilité"),
        (Self::Star, "Favoris"),
        (Self::Check, "Validation"),
        (Self::Warning, "Avertissement"),
        (Self::Window, "Fenêtre"),
    ];

    pub fn application(icon: &str, categories: &str, terminal: bool) -> Self {
        let hint = icon.rsplit('/').next().unwrap_or(icon).to_ascii_lowercase();
        for (names, glyph) in [
            (&["terminal", "konsole", "foot"][..], Self::Terminal),
            (
                &["browser", "firefox", "chrome", "chromium", "epiphany"],
                Self::Browser,
            ),
            (
                &["folder", "file-manager", "nautilus", "thunar", "dolphin"],
                Self::Folder,
            ),
            (&["accessibility", "orca"], Self::Accessibility),
            (&["bluetooth"], Self::Bluetooth),
            (&["preferences", "settings"], Self::Settings),
            (&["mail", "thunderbird"], Self::Mail),
            (&["chat", "signal", "matrix", "discord"], Self::Chat),
            (&["pdf", "evince", "okular"], Self::Pdf),
            (&["impress", "presentation"], Self::Presentation),
            (&["weather", "meteo"], Self::Weather),
            (&["maps", "marble"], Self::Map),
            (&["clock", "timer"], Self::Clock),
            (&["contacts", "address-book"], Self::Contacts),
            (&["notes", "note", "joplin"], Self::Notes),
            (&["clipboard", "copyq"], Self::Clipboard),
            (&["printer", "print"], Self::Printer),
            (
                &["screen-capture", "screenshot", "flameshot"],
                Self::Scissors,
            ),
            (&["microphone", "audacity"], Self::Microphone),
            (&["headphones", "headset"], Self::Headphones),
            (&["volume-control", "pavucontrol", "speaker"], Self::Speaker),
            (&["disk", "gparted", "drive"], Self::Drives),
            (&["battery", "power-stats"], Self::Battery),
            (&["wireless", "wifi", "wi-fi"], Self::Wifi),
            (&["trash", "recycle"], Self::Trash),
            (&["editor", "text", "gedit", "geany", "vim"], Self::Text),
            (&["paint", "gimp", "krita", "inkscape"], Self::Paint),
            (&["photos", "image", "gallery"], Self::Image),
            (&["camera", "webcam"], Self::Camera),
            (&["audio", "music", "rhythmbox"], Self::Music),
            (&["video", "movie", "vlc"], Self::Video),
            (&["calculator", "calc"], Self::Calculator),
            (&["calendar", "agenda"], Self::Calendar),
            (&["database"], Self::Database),
            (&["archive", "compress", ".ark"], Self::Archive),
            (&["security", "password", "keepass"], Self::Shield),
            (&["software", "package", "synaptic"], Self::Package),
            (&["download", "torrent"], Self::Download),
            (&["cloud", "sync", "nextcloud"], Self::Cloud),
            (&["monitor", "resources", "taskmanager"], Self::Monitor),
            (&["help", "manual", "yelp"], Self::Help),
        ] {
            if names.iter().any(|name| hint.contains(name))
                || hint == "ark" && glyph == Self::Archive
            {
                return glyph;
            }
        }

        categories
            .split(';')
            .find_map(|category| {
                Some(match category {
                    "Accessibility" => Self::Accessibility,
                    "WebBrowser" => Self::Browser,
                    "FileManager" => Self::Folder,
                    "Presentation" => Self::Presentation,
                    "Geography" | "Maps" => Self::Map,
                    "Clock" => Self::Clock,
                    "ContactManagement" => Self::Contacts,
                    "Printing" => Self::Printer,
                    "Recorder" => Self::Microphone,
                    "DiskUtility" | "Filesystem" => Self::Drives,
                    "Weather" => Self::Weather,
                    "Settings" | "DesktopSettings" => Self::Settings,
                    "Email" => Self::Mail,
                    "InstantMessaging" | "Chat" => Self::Chat,
                    "TextEditor" | "WordProcessor" => Self::Text,
                    "Photography" => Self::Image,
                    "Audio" => Self::Music,
                    "Video" | "AudioVideo" => Self::Video,
                    "Game" => Self::Game,
                    "Calculator" => Self::Calculator,
                    "Development" => Self::Code,
                    "Database" => Self::Database,
                    "Security" => Self::Shield,
                    "Archiving" => Self::Archive,
                    "Calendar" => Self::Calendar,
                    "Education" | "Documentation" => Self::Book,
                    "Spreadsheet" => Self::Chart,
                    "Science" => Self::Science,
                    _ => return None,
                })
            })
            .unwrap_or_else(|| {
                if terminal {
                    return Self::Terminal;
                }
                categories
                    .split(';')
                    .find_map(|category| {
                        Some(match category {
                            "Network" => Self::Network,
                            "Graphics" => Self::Image,
                            "Office" => Self::Text,
                            _ => return None,
                        })
                    })
                    .unwrap_or(Self::Apps)
            })
    }
}

pub struct IconPalette {
    top: Rgb,
    bottom: Rgb,
    border: Rgb,
    ink: Rgb,
}

impl IconPalette {
    pub fn for_shell(config: &Config, theme: Option<&ThemeDocument>) -> Self {
        let manual;
        let theme = match theme {
            Some(theme) => theme,
            None => {
                manual = manual_palette(&config.theme);
                &manual
            }
        };
        Self::new(theme.colors.surface, theme.colors.primary)
    }

    pub fn new(surface: Rgb, accent: Rgb) -> Self {
        let dark = contrast_ratio(Rgb::WHITE, surface) > contrast_ratio(Rgb::BLACK, surface);
        let top = surface.mix(accent, if dark { 0.20 } else { 0.10 });
        let bottom = surface.mix(accent, if dark { 0.08 } else { 0.04 });
        let border = surface.mix(accent, if dark { 0.48 } else { 0.26 });
        let fallback = if dark { Rgb::WHITE } else { Rgb::BLACK };
        let ink = (0..=20)
            .map(|step| accent.mix(fallback, step as f32 / 20.0))
            .find(|color| contrast_ratio(*color, top).min(contrast_ratio(*color, bottom)) >= 4.5)
            .unwrap_or(fallback);
        Self {
            top,
            bottom,
            border,
            ink,
        }
    }

    pub fn ink(&self) -> UiColor {
        UiColor::rgba(self.ink.r, self.ink.g, self.ink.b, 255)
    }

    pub fn draw_badge(&self, canvas: &mut Canvas, glyph: Glyph, x: i32, y: i32, side: i32) {
        let origin = (x - side / 2, y - side / 2);
        let radius = side / 3;
        let opaque = |color: Rgb| UiColor::rgba(color.r, color.g, color.b, 255);
        canvas.fill_round_rect_gradient(
            origin.0,
            origin.1,
            side,
            side,
            radius,
            opaque(self.top),
            opaque(self.bottom),
        );
        canvas.stroke_round_rect(
            origin.0,
            origin.1,
            side,
            side,
            radius,
            1,
            opaque(self.border),
        );
        draw(canvas, glyph, x, y, side * 2 / 3, self.ink());
    }
}

pub fn catalogue(surface: Rgb, accent: Rgb, text: Rgb) -> anyhow::Result<Vec<u8>> {
    const COLS: usize = 6;
    const WIDTH: i32 = 102;
    const HEIGHT: i32 = 69;
    let rows = Glyph::CATALOGUE.len().div_ceil(COLS);
    let mut canvas = Canvas::new(COLS as i32 * WIDTH, rows as i32 * HEIGHT)
        .expect("valid icon catalogue dimensions");
    let fonts = Fonts::load(None);
    let palette = IconPalette::new(surface, accent);
    let opaque = |color: Rgb| UiColor::rgba(color.r, color.g, color.b, 255);
    for (index, &(glyph, label)) in Glyph::CATALOGUE.iter().enumerate() {
        let x = (index % COLS) as i32 * WIDTH;
        let y = (index / COLS) as i32 * HEIGHT;
        canvas.fill_round_rect(x + 3, y + 3, WIDTH - 6, HEIGHT - 6, 10, opaque(surface));
        palette.draw_badge(&mut canvas, glyph, x + WIDTH / 2, y + 26, 36);
        let label = canvas.ellipsize(&fonts, label, 11.0, WIDTH - 12);
        let width = canvas.text_width(&fonts, &label, 11.0, false);
        canvas.text(
            &fonts,
            &label,
            x + (WIDTH - width) / 2,
            y + 47,
            11.0,
            opaque(text),
            false,
        );
    }
    canvas.encode_png()
}

/// Draws a glyph centered at `(x, y)` in a square of logical pixels.
pub fn draw(canvas: &mut Canvas, glyph: Glyph, x: i32, y: i32, size: i32, color: UiColor) {
    let factor = size as f32 / 20.0;
    let point = |p: (i32, i32)| {
        (
            x as f32 + (p.0 - 10) as f32 * factor,
            y as f32 + (p.1 - 10) as f32 * factor,
        )
    };
    let mut shape = Shape {
        canvas,
        map: point,
        width: (1.55 * factor).max(1.0),
        factor,
        color,
    };
    match glyph {
        Glyph::Apps => {
            for (a, b) in [(3, 3), (11, 3), (3, 11), (11, 11)] {
                shape.path(&[(a, b), (a + 5, b), (a + 5, b + 5), (a, b + 5), (a, b)]);
            }
        }
        Glyph::Browser => {
            shape.circle(10, 10, 8);
            shape.path(&[(2, 10), (18, 10)]);
            shape.path(&[
                (10, 2),
                (6, 7),
                (6, 13),
                (10, 18),
                (14, 13),
                (14, 7),
                (10, 2),
            ]);
        }
        Glyph::Folder => shape.path(&[(2, 5), (8, 5), (10, 7), (18, 7), (18, 16), (2, 16), (2, 5)]),
        Glyph::Text => {
            shape.path(&[(4, 2), (12, 2), (16, 6), (16, 18), (4, 18), (4, 2)]);
            shape.path(&[(12, 2), (12, 6), (16, 6)]);
            shape.path(&[(7, 10), (13, 10)]);
            shape.path(&[(7, 14), (13, 14)]);
        }
        Glyph::Terminal => {
            shape.path(&[(2, 4), (18, 4), (18, 16), (2, 16), (2, 4)]);
            shape.path(&[(5, 7), (8, 10), (5, 13)]);
            shape.path(&[(10, 13), (15, 13)]);
        }
        Glyph::Settings => {
            shape.circle(10, 10, 3);
            shape.path(&[
                (8, 2),
                (12, 2),
                (13, 5),
                (16, 4),
                (18, 8),
                (16, 10),
                (18, 12),
                (16, 16),
                (13, 15),
                (12, 18),
                (8, 18),
                (7, 15),
                (4, 16),
                (2, 12),
                (4, 10),
                (2, 8),
                (4, 4),
                (7, 5),
                (8, 2),
            ]);
        }
        Glyph::Mail => {
            shape.path(&[(2, 5), (18, 5), (18, 15), (2, 15), (2, 5)]);
            shape.path(&[(2, 6), (10, 11), (18, 6)]);
        }
        Glyph::Chat => {
            shape.path(&[
                (3, 4),
                (17, 4),
                (17, 13),
                (9, 13),
                (5, 17),
                (5, 13),
                (3, 13),
                (3, 4),
            ]);
            shape.path(&[(6, 8), (14, 8)]);
        }
        Glyph::Image | Glyph::Camera => {
            shape.path(&[(2, 4), (18, 4), (18, 16), (2, 16), (2, 4)]);
            if glyph == Glyph::Image {
                shape.circle(7, 8, 1);
                shape.path(&[(3, 14), (8, 10), (11, 13), (15, 8), (18, 12)]);
            } else {
                shape.circle(10, 10, 4);
                shape.path(&[(6, 4), (7, 2), (13, 2), (14, 4)]);
            }
        }
        Glyph::Music => {
            shape.path(&[(7, 14), (7, 5), (17, 3), (17, 12)]);
            shape.circle(5, 14, 2);
            shape.circle(15, 12, 2);
        }
        Glyph::Video => {
            shape.path(&[(2, 4), (18, 4), (18, 16), (2, 16), (2, 4)]);
            shape.path(&[(8, 7), (14, 10), (8, 13), (8, 7)]);
        }
        Glyph::Game => {
            shape.path(&[
                (2, 13),
                (4, 6),
                (16, 6),
                (18, 13),
                (15, 15),
                (12, 12),
                (8, 12),
                (5, 15),
                (2, 13),
            ]);
            shape.path(&[(5, 9), (9, 9)]);
            shape.path(&[(7, 7), (7, 11)]);
            shape.circle(14, 9, 1);
        }
        Glyph::Calculator => {
            shape.path(&[(4, 2), (16, 2), (16, 18), (4, 18), (4, 2)]);
            shape.path(&[(7, 6), (13, 6)]);
            for x in [7, 13] {
                for y in [10, 14] {
                    shape.circle(x, y, 1);
                }
            }
        }
        Glyph::Code => {
            shape.path(&[(6, 5), (2, 10), (6, 15)]);
            shape.path(&[(14, 5), (18, 10), (14, 15)]);
            shape.path(&[(12, 4), (8, 16)]);
        }
        Glyph::Database => {
            shape.path(&[
                (3, 5),
                (6, 3),
                (14, 3),
                (17, 5),
                (14, 7),
                (6, 7),
                (3, 5),
                (3, 15),
                (6, 17),
                (14, 17),
                (17, 15),
                (17, 5),
            ]);
            shape.path(&[(3, 10), (6, 12), (14, 12), (17, 10)]);
        }
        Glyph::Shield => {
            shape.path(&[
                (3, 5),
                (10, 2),
                (17, 5),
                (16, 13),
                (10, 18),
                (4, 13),
                (3, 5),
            ]);
            shape.path(&[(7, 10), (9, 12), (13, 8)]);
        }
        Glyph::Archive | Glyph::Package => {
            shape.path(&[
                (3, 6),
                (10, 2),
                (17, 6),
                (17, 15),
                (10, 18),
                (3, 15),
                (3, 6),
                (10, 9),
                (17, 6),
            ]);
            shape.path(&[(10, 9), (10, 18)]);
            if glyph == Glyph::Archive {
                shape.path(&[(7, 4), (14, 7), (14, 10)]);
            }
        }
        Glyph::Calendar => {
            shape.path(&[(3, 4), (17, 4), (17, 17), (3, 17), (3, 4)]);
            shape.path(&[(3, 8), (17, 8)]);
            shape.path(&[(6, 2), (6, 6)]);
            shape.path(&[(14, 2), (14, 6)]);
            shape.circle(10, 12, 1);
        }
        Glyph::Book => {
            shape.path(&[
                (2, 4),
                (7, 4),
                (10, 6),
                (13, 4),
                (18, 4),
                (18, 15),
                (13, 15),
                (10, 17),
                (7, 15),
                (2, 15),
                (2, 4),
            ]);
            shape.path(&[(10, 6), (10, 17)]);
        }
        Glyph::Chart => {
            shape.path(&[(3, 3), (3, 17), (18, 17)]);
            for (x, h) in [(7, 7), (11, 11), (15, 14)] {
                shape.path(&[(x, 15), (x, 17 - h)]);
            }
        }
        Glyph::Science => {
            shape.path(&[(7, 2), (13, 2)]);
            shape.path(&[
                (8, 2),
                (8, 8),
                (3, 15),
                (5, 18),
                (15, 18),
                (17, 15),
                (12, 8),
                (12, 2),
            ]);
            shape.path(&[(5, 13), (15, 13)]);
        }
        Glyph::Paint => {
            shape.path(&[(3, 17), (4, 13), (14, 3), (17, 6), (7, 16), (3, 17)]);
            shape.path(&[(12, 5), (15, 8)]);
        }
        Glyph::Download => {
            shape.path(&[(10, 2), (10, 12), (6, 8), (10, 12), (14, 8)]);
            shape.path(&[(3, 13), (3, 17), (17, 17), (17, 13)]);
        }
        Glyph::Cloud => shape.path(&[
            (5, 15),
            (2, 12),
            (4, 9),
            (7, 9),
            (8, 5),
            (12, 4),
            (15, 8),
            (18, 9),
            (19, 12),
            (17, 15),
            (5, 15),
        ]),
        Glyph::Monitor => {
            shape.path(&[(2, 4), (18, 4), (18, 14), (2, 14), (2, 4)]);
            shape.path(&[(10, 14), (10, 17)]);
            shape.path(&[(7, 17), (13, 17)]);
        }
        Glyph::Network => {
            shape.path(&[(10, 4), (10, 10), (4, 10), (4, 15)]);
            shape.path(&[(10, 10), (16, 10), (16, 15)]);
            for (a, b) in [(10, 3), (4, 16), (16, 16)] {
                shape.circle(a, b, 1);
            }
        }
        Glyph::Bluetooth => shape.path(&[(5, 5), (14, 14), (10, 18), (10, 2), (14, 6), (5, 15)]),
        Glyph::Lock => {
            shape.path(&[(4, 9), (16, 9), (16, 17), (4, 17), (4, 9)]);
            shape.path(&[(6, 9), (6, 6), (8, 3), (12, 3), (14, 6), (14, 9)]);
            shape.circle(10, 13, 1);
        }
        Glyph::Help => {
            shape.circle(10, 10, 8);
            shape.path(&[(7, 7), (8, 5), (12, 5), (13, 7), (10, 10), (10, 12)]);
            shape.circle(10, 15, 1);
        }
        Glyph::Accessibility => {
            shape.circle(10, 4, 2);
            shape.path(&[(4, 8), (16, 8)]);
            shape.path(&[(10, 7), (10, 12), (6, 17)]);
            shape.path(&[(10, 12), (14, 17)]);
        }
        Glyph::Minimize => shape.path(&[(5, 13), (15, 13)]),
        Glyph::Maximize => shape.path(&[(5, 5), (15, 5), (15, 15), (5, 15), (5, 5)]),
        Glyph::Restore => {
            shape.path(&[(4, 7), (13, 7), (13, 16), (4, 16), (4, 7)]);
            shape.path(&[(7, 7), (7, 4), (16, 4), (16, 13), (13, 13)]);
        }
        Glyph::Presentation => {
            shape.path(&[(2, 4), (18, 4), (18, 13), (2, 13), (2, 4)]);
            shape.path(&[(10, 13), (10, 17), (6, 19)]);
            shape.path(&[(10, 17), (14, 19)]);
            shape.path(&[(5, 10), (8, 8), (11, 10), (15, 6)]);
        }
        Glyph::Pdf => {
            shape.path(&[(4, 2), (12, 2), (16, 6), (16, 18), (4, 18), (4, 2)]);
            shape.path(&[(12, 2), (12, 6), (16, 6)]);
            shape.path(&[(6, 14), (9, 8), (11, 12), (14, 14), (6, 14)]);
        }
        Glyph::Map => {
            shape.path(&[
                (2, 5),
                (7, 3),
                (13, 5),
                (18, 3),
                (18, 15),
                (13, 17),
                (7, 15),
                (2, 17),
                (2, 5),
            ]);
            shape.path(&[(7, 3), (7, 15)]);
            shape.path(&[(13, 5), (13, 17)]);
        }
        Glyph::Weather => {
            shape.path(&[
                (3, 16),
                (2, 13),
                (4, 11),
                (7, 11),
                (9, 8),
                (13, 8),
                (15, 11),
                (18, 12),
                (18, 15),
                (16, 16),
                (3, 16),
            ]);
            shape.path(&[(5, 8), (6, 5), (9, 4), (12, 5)]);
        }
        Glyph::Clock => {
            shape.circle(10, 10, 8);
            shape.path(&[(10, 5), (10, 10), (14, 12)]);
        }
        Glyph::Contacts => {
            shape.path(&[(3, 3), (17, 3), (17, 17), (3, 17), (3, 3)]);
            shape.circle(10, 8, 2);
            shape.path(&[(6, 14), (7, 12), (13, 12), (14, 14)]);
        }
        Glyph::Notes => {
            shape.path(&[(4, 2), (16, 2), (16, 14), (12, 18), (4, 18), (4, 2)]);
            shape.path(&[(12, 18), (12, 14), (16, 14)]);
            shape.path(&[(7, 6), (13, 6)]);
            shape.path(&[(7, 10), (13, 10)]);
        }
        Glyph::Clipboard => {
            shape.path(&[(6, 4), (3, 4), (3, 18), (17, 18), (17, 4), (14, 4)]);
            shape.path(&[(6, 2), (14, 2), (14, 6), (6, 6), (6, 2)]);
            shape.path(&[(7, 10), (13, 10)]);
            shape.path(&[(7, 14), (12, 14)]);
        }
        Glyph::Printer => {
            shape.path(&[(4, 7), (4, 3), (16, 3), (16, 7)]);
            shape.path(&[(5, 14), (2, 14), (2, 7), (18, 7), (18, 14), (15, 14)]);
            shape.path(&[(5, 12), (15, 12), (15, 17), (5, 17), (5, 12)]);
            shape.circle(14, 10, 1);
        }
        Glyph::Scissors => {
            shape.circle(5, 6, 2);
            shape.circle(5, 14, 2);
            shape.path(&[(7, 7), (17, 15)]);
            shape.path(&[(7, 13), (17, 5)]);
        }
        Glyph::Microphone => {
            shape.path(&[
                (8, 3),
                (12, 3),
                (13, 5),
                (13, 10),
                (12, 12),
                (8, 12),
                (7, 10),
                (7, 5),
                (8, 3),
            ]);
            shape.path(&[(4, 9), (4, 12), (7, 15), (13, 15), (16, 12), (16, 9)]);
            shape.path(&[(10, 15), (10, 18)]);
            shape.path(&[(7, 18), (13, 18)]);
        }
        Glyph::Speaker => {
            shape.path(&[(3, 7), (7, 7), (11, 4), (11, 16), (7, 13), (3, 13), (3, 7)]);
            shape.path(&[(14, 7), (16, 10), (14, 13)]);
            shape.path(&[(16, 5), (19, 10), (16, 15)]);
        }
        Glyph::Headphones => {
            shape.path(&[(3, 12), (3, 8), (6, 4), (14, 4), (17, 8), (17, 12)]);
            shape.path(&[(3, 11), (6, 11), (6, 17), (3, 17), (3, 11)]);
            shape.path(&[(14, 11), (17, 11), (17, 17), (14, 17), (14, 11)]);
        }
        Glyph::Drives => {
            shape.path(&[
                (2, 11),
                (6, 4),
                (14, 4),
                (18, 11),
                (18, 16),
                (2, 16),
                (2, 11),
                (18, 11),
            ]);
            shape.circle(14, 13, 1);
        }
        Glyph::Usb => {
            shape.path(&[(10, 18), (10, 3)]);
            shape.path(&[(8, 5), (10, 3), (12, 5)]);
            shape.path(&[(10, 14), (5, 11), (5, 7)]);
            shape.circle(5, 6, 1);
            shape.path(&[
                (10, 12),
                (15, 10),
                (15, 7),
                (13, 7),
                (13, 5),
                (16, 5),
                (16, 7),
                (15, 7),
            ]);
        }
        Glyph::Battery => {
            shape.path(&[(2, 6), (16, 6), (16, 14), (2, 14), (2, 6)]);
            shape.path(&[(16, 8), (18, 8), (18, 12), (16, 12)]);
            shape.path(&[(10, 7), (7, 10), (11, 10), (9, 13)]);
        }
        Glyph::Wifi => {
            shape.path(&[(2, 7), (6, 4), (14, 4), (18, 7)]);
            shape.path(&[(5, 10), (8, 8), (12, 8), (15, 10)]);
            shape.path(&[(8, 13), (12, 13)]);
            shape.circle(10, 16, 1);
        }
        Glyph::Search => {
            shape.circle(8, 8, 5);
            shape.path(&[(12, 12), (17, 17)]);
        }
        Glyph::Refresh => {
            shape.path(&[
                (16, 7),
                (13, 4),
                (7, 4),
                (4, 7),
                (3, 11),
                (6, 15),
                (11, 17),
                (16, 14),
            ]);
            shape.path(&[(16, 3), (16, 7), (12, 7)]);
        }
        Glyph::Power => {
            shape.path(&[(10, 2), (10, 9)]);
            shape.path(&[
                (6, 4),
                (3, 8),
                (3, 13),
                (7, 17),
                (13, 17),
                (17, 13),
                (17, 8),
                (14, 4),
            ]);
        }
        Glyph::Logout => {
            shape.path(&[(10, 3), (3, 3), (3, 17), (10, 17)]);
            shape.path(&[(8, 10), (18, 10)]);
            shape.path(&[(14, 6), (18, 10), (14, 14)]);
        }
        Glyph::Trash => {
            shape.path(&[(3, 6), (17, 6)]);
            shape.path(&[(5, 6), (6, 17), (14, 17), (15, 6)]);
            shape.path(&[(7, 6), (7, 3), (13, 3), (13, 6)]);
            shape.path(&[(9, 9), (9, 14)]);
            shape.path(&[(12, 9), (12, 14)]);
        }
        Glyph::Link => {
            shape.path(&[(8, 7), (5, 7), (2, 10), (2, 13), (5, 16), (9, 16), (12, 13)]);
            shape.path(&[
                (8, 7),
                (11, 4),
                (15, 4),
                (18, 7),
                (18, 10),
                (15, 13),
                (12, 13),
            ]);
            shape.path(&[(7, 12), (13, 8)]);
        }
        Glyph::Eye => {
            shape.path(&[
                (2, 10),
                (6, 6),
                (10, 5),
                (14, 6),
                (18, 10),
                (14, 14),
                (10, 15),
                (6, 14),
                (2, 10),
            ]);
            shape.circle(10, 10, 2);
        }
        Glyph::Star => {
            shape.path(&[
                (10, 2),
                (12, 7),
                (18, 8),
                (14, 12),
                (15, 18),
                (10, 15),
                (5, 18),
                (6, 12),
                (2, 8),
                (8, 7),
                (10, 2),
            ]);
        }
        Glyph::Check => shape.path(&[(4, 10), (8, 14), (16, 6)]),
        Glyph::Warning => {
            shape.path(&[(10, 3), (18, 17), (2, 17), (10, 3)]);
            shape.path(&[(10, 8), (10, 12)]);
            shape.circle(10, 14, 1);
        }
        Glyph::Window => {
            shape.path(&[(2, 4), (18, 4), (18, 16), (2, 16), (2, 4)]);
            shape.path(&[(2, 8), (18, 8)]);
            shape.path(&[(5, 6), (7, 6)]);
        }
        Glyph::Close => {
            shape.path(&[(5, 5), (15, 15)]);
            shape.path(&[(15, 5), (5, 15)]);
        }
    }
}

struct Shape<'a, F> {
    canvas: &'a mut Canvas,
    map: F,
    width: f32,
    factor: f32,
    color: UiColor,
}

impl<F: Fn((i32, i32)) -> (f32, f32)> Shape<'_, F> {
    fn path(&mut self, points: &[(i32, i32)]) {
        for pair in points.windows(2) {
            self.canvas.line(
                (self.map)(pair[0]),
                (self.map)(pair[1]),
                self.width,
                self.color,
            );
        }
    }

    fn circle(&mut self, x: i32, y: i32, radius: i32) {
        let (x, y) = (self.map)((x, y));
        self.canvas.stroke_circle(
            x.round() as i32,
            y.round() as i32,
            (radius as f32 * self.factor).round().max(1.0) as i32,
            self.width.round().max(1.0) as i32,
            self.color,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_follow_a_single_accessible_bubblecolor_accent() {
        let accent = Rgb::new(161, 177, 237);
        let dark = IconPalette::new(Rgb::new(20, 24, 32), accent);
        assert_eq!(dark.ink, accent);
        let lighter = IconPalette::new(Rgb::new(245, 243, 248), accent);
        for palette in [dark, lighter] {
            assert!(contrast_ratio(palette.ink, palette.top) >= 4.5);
            assert!(contrast_ratio(palette.ink, palette.bottom) >= 4.5);
        }
        let changed = IconPalette::new(Rgb::new(20, 24, 32), Rgb::new(105, 226, 180));
        assert_ne!(changed.ink, accent);
    }
}
