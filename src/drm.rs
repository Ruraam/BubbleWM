//! Native DRM/KMS backend.
//!
//! The backend is implemented on top of Smithay's udev/libseat/GBM stack. It
//! takes over the primary GPU on a bare TTY, runs a libinput event loop and
//! presents the same scene as the nested Winit backend.
//!
//! The primary GPU is monitored for connector changes throughout the session.

use std::{
    os::unix::fs::MetadataExt,
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow};
use smithay::{
    backend::{
        allocator::{
            Fourcc,
            format::FormatSet,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{
            DrmDevice, DrmDeviceFd, DrmError, DrmEvent, DrmNode,
            compositor::{FrameError, FrameFlags, RenderFrameError},
            exporter::gbm::GbmFramebufferExporter,
            output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements},
        },
        egl::{EGLContext, EGLDisplay, context::ContextPriority},
        input::InputEvent,
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{ImportMemWl, gles::GlesRenderer},
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
        udev::{UdevBackend, UdevEvent, all_gpus, primary_gpu},
    },
    output::{Mode as WlMode, Output, PhysicalProperties, Scale},
    reexports::{
        calloop::{
            EventLoop, Interest, LoopHandle, Mode, PostAction,
            generic::Generic,
            timer::{TimeoutAction, Timer},
        },
        drm::{
            Device as _,
            control::{Mode as DrmMode, ModeTypeFlags, connector, crtc},
        },
        input::{Device as InputDevice, DeviceCapability, Libinput},
        rustix::fs::OFlags,
        wayland_server::Display,
    },
    utils::{DeviceFd, Logical, Point, Rectangle, Transform},
    wayland::socket::ListeningSocketSource,
};
use smithay_drm_extras::drm_scanner::{DrmScanEvent, DrmScanner};
use tracing::{debug, error, info, warn};

use crate::{
    compositor::{CompositorStateData, install_signal_handlers, shutdown_requested},
    config::{Config, ConfigFiles, DisplaysConfig},
    ipc::{CoreCommandReceiver, IpcRuntime},
    render::BubbleRenderElement,
};

/// Scanout formats tried in order when creating the primary plane swapchain.
const SUPPORTED_FORMATS: &[Fourcc] = &[
    Fourcc::Abgr2101010,
    Fourcc::Argb2101010,
    Fourcc::Abgr8888,
    Fourcc::Argb8888,
];

type BubbleDrmManager = DrmOutputManager<
    GbmAllocator<DrmDeviceFd>,
    GbmFramebufferExporter<DrmDeviceFd>,
    (),
    DrmDeviceFd,
>;

type BubbleDrmOutput =
    DrmOutput<GbmAllocator<DrmDeviceFd>, GbmFramebufferExporter<DrmDeviceFd>, (), DrmDeviceFd>;

struct DrmBackend {
    /// Kept alive for the lifetime of the seat session.
    _session: LibSeatSession,
    /// Clone of the libinput context, used for suspend/resume.
    libinput: Libinput,
    manager: BubbleDrmManager,
    outputs: Vec<DrmHead>,
    displays: DisplaysConfig,
    disable_overlays: bool,
    renderer: GlesRenderer,
    render_scheduled: bool,
    frame_duration: Duration,
    start_time: Instant,
    last_frame_callbacks: Instant,
    keyboards: Vec<InputDevice>,
}

struct DrmHead {
    output: Output,
    scanout: BubbleDrmOutput,
    crtc: crtc::Handle,
    connector: connector::Handle,
    mode: DrmMode,
    frame_pending: bool,
}

struct DrmState {
    compositor: CompositorStateData,
    backend: DrmBackend,
    handle: LoopHandle<'static, DrmState>,
    ipc_commands: Option<CoreCommandReceiver>,
}

impl DrmState {
    /// Schedules a repaint, coalescing multiple requests into one callback.
    fn schedule_render(&mut self, delay: Duration) {
        if self.backend.render_scheduled
            || self.backend.outputs.iter().all(|head| head.frame_pending)
        {
            return;
        }
        self.backend.render_scheduled = true;

        if delay.is_zero() {
            self.handle.insert_idle(|data: &mut DrmState| {
                data.backend.render_scheduled = false;
                data.render();
            });
        } else {
            self.handle
                .insert_source(Timer::from_duration(delay), |_, _, data: &mut DrmState| {
                    data.backend.render_scheduled = false;
                    data.render();
                    TimeoutAction::Drop
                })
                .map_err(|error| anyhow!("cannot schedule a DRM repaint: {error}"))
                .ok();
        }
    }

    fn request_redraw(&mut self) {
        self.schedule_render(Duration::ZERO);
    }

    /// Submits independent frames to the CRTCs that have completed their last flip.
    fn render(&mut self) {
        self.compositor.propagate_overlay_damage();
        let mut retry = false;
        let mut empty = false;
        let mut reset = false;
        for head in &mut self.backend.outputs {
            if head.frame_pending {
                continue;
            }
            let (elements, clear_color) = self
                .compositor
                .render_output(&head.output, &mut self.backend.renderer);
            match head.scanout.render_frame(
                &mut self.backend.renderer,
                &elements,
                clear_color,
                FrameFlags::DEFAULT,
            ) {
                Ok(frame) if frame.is_empty => empty = true,
                Ok(_) => match head.scanout.queue_frame(()) {
                    Ok(()) => head.frame_pending = true,
                    Err(error) => {
                        warn!(%error, output = %head.output.name(), "cannot queue a DRM frame");
                        retry = true;
                    }
                },
                Err(RenderFrameError::PrepareFrame(FrameError::DrmError(
                    DrmError::DeviceInactive,
                ))) => {
                    debug!("DRM device is inactive; waiting for session resume");
                    return;
                }
                Err(error) => {
                    reset |= matches!(
                        &error,
                        RenderFrameError::PrepareFrame(FrameError::DrmError(DrmError::TestFailed(
                            _
                        )))
                    );
                    warn!(%error, output = %head.output.name(), "cannot render a DRM frame");
                    retry = true;
                }
            }
        }
        if reset && let Err(error) = self.backend.manager.device_mut().reset_state() {
            warn!(%error, "cannot reset the DRM device state");
        }
        if retry {
            self.schedule_render(self.backend.frame_duration);
        }
        if empty && !self.backend.outputs.iter().any(|head| head.frame_pending) {
            // Clients may need a callback before they can submit their next
            // buffer, even when none of the scanouts queued a flip.
            let now = Instant::now();
            let elapsed = now.duration_since(self.backend.last_frame_callbacks);
            let delay = self.backend.frame_duration.saturating_sub(elapsed);
            if delay.is_zero() {
                self.send_frame_callbacks(now);
            } else {
                self.schedule_render(delay);
            }
        }
    }

    fn frame_finished(&mut self, crtc: crtc::Handle) {
        let Some(head) = self
            .backend
            .outputs
            .iter_mut()
            .find(|head| head.crtc == crtc && head.frame_pending)
        else {
            return;
        };
        head.frame_pending = false;
        if let Err(error) = head.scanout.frame_submitted() {
            warn!(%error, output = %head.output.name(), "cannot complete a DRM frame");
        }
        let now = Instant::now();
        // Two simultaneous vblanks must not double the callback rate.
        if now.duration_since(self.backend.last_frame_callbacks)
            >= self.backend.frame_duration.mul_f64(0.5)
        {
            self.send_frame_callbacks(now);
        }
        self.schedule_render(self.backend.frame_duration.mul_f64(0.6));
    }

    fn send_frame_callbacks(&mut self, now: Instant) {
        self.backend.last_frame_callbacks = now;
        let time = now.duration_since(self.backend.start_time).as_millis() as u32;
        self.compositor.send_frame_callbacks(time);
        if let Err(error) = self.compositor.flush_clients() {
            warn!(%error, "cannot flush Wayland clients");
        }
    }

    fn rescan_outputs(&mut self) {
        let backend = &mut self.backend;
        if !backend.manager.device().is_active() {
            return;
        }
        let connectors = match connected_outputs(backend.manager.device()) {
            Ok(connectors) => connectors,
            Err(error) => {
                warn!(%error, "cannot refresh DRM connectors");
                return;
            }
        };
        let previous_count = backend.outputs.len();
        backend.outputs.retain(|head| {
            connectors.iter().any(|(connector, crtc, mode)| {
                connector.handle() == head.connector && *crtc == head.crtc && *mode == head.mode
            })
        });
        let mut changed = previous_count != backend.outputs.len();
        for (connector, crtc, mode) in connectors {
            if backend
                .outputs
                .iter()
                .any(|head| head.connector == connector.handle())
            {
                continue;
            }
            match initialize_head(
                &mut backend.manager,
                &mut backend.renderer,
                &backend.displays,
                backend.disable_overlays,
                &connector,
                crtc,
                mode,
            ) {
                Ok(head) => {
                    changed = true;
                    backend.outputs.push(head);
                }
                Err(error) => warn!(%error, "cannot enable a hotplugged output"),
            }
        }
        if changed {
            let layout = output_layout(&backend.displays, &mut backend.outputs);
            backend.frame_duration = frame_interval(&backend.outputs);
            self.compositor.set_drm_outputs(&layout);
            info!(outputs = backend.outputs.len(), "DRM output layout changed");
            self.request_redraw();
        }
    }

    /// Periodic housekeeping shared with the Winit backend.
    fn tick(&mut self) {
        let compositor = &mut self.compositor;
        if let Some(ipc_commands) = &self.ipc_commands {
            ipc_commands.dispatch_pending(|request| compositor.handle_ipc_request(request));
        }

        let blanked_before = self.compositor.is_blanked();
        self.compositor.housekeeping();
        let blanked_after = self.compositor.is_blanked();

        if blanked_before != blanked_after
            || self.compositor.overlays_dirty()
            || self.compositor.animations_active()
        {
            self.request_redraw();
        }
    }
}

/// Returns the primary DRM device path, honoring `BUBBLEWM_DRM_DEVICE`.
fn find_primary_device(seat: &str) -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("BUBBLEWM_DRM_DEVICE") {
        return Ok(PathBuf::from(path));
    }

    if let Ok(Some(path)) = primary_gpu(seat) {
        return Ok(path);
    }

    let devices = all_gpus(seat).context("cannot enumerate DRM devices")?;
    devices
        .into_iter()
        .find(|path| {
            DrmNode::from_path(path)
                .map(|node| node.ty() == smithay::backend::drm::NodeType::Primary)
                .unwrap_or(false)
        })
        .context("no primary DRM device found on this seat")
}

/// Collects usable connector/CRTC pairs in a deterministic left-to-right order.
fn connected_outputs(device: &DrmDevice) -> Result<Vec<(connector::Info, crtc::Handle, DrmMode)>> {
    let mut scanner: DrmScanner = DrmScanner::new();
    let mut outputs = scanner
        .scan_connectors(device)
        .context("cannot scan DRM connectors")?
        .into_iter()
        .filter_map(|event| {
            let DrmScanEvent::Connected {
                connector,
                crtc: Some(crtc),
            } = event
            else {
                return None;
            };
            let mode = connector
                .modes()
                .iter()
                .find(|mode| mode.mode_type().contains(ModeTypeFlags::PREFERRED))
                .or_else(|| connector.modes().first())
                .copied()?;
            Some((connector, crtc, mode))
        })
        .collect::<Vec<_>>();
    outputs.sort_by_key(|(connector, _, _)| {
        (connector.interface().as_str(), connector.interface_id())
    });
    Ok(outputs)
}

fn prepare_output(connector: &connector::Info, mode: WlMode, displays: &DisplaysConfig) -> Output {
    let interface = connector.interface().as_str();
    let (width, height) = connector.size().unwrap_or((0, 0));
    let output = Output::new(
        format!("{interface}-{}", connector.interface_id()),
        PhysicalProperties {
            size: (width as i32, height as i32).into(),
            subpixel: connector.subpixel().into(),
            make: "BubbleOS".into(),
            model: format!("BubbleWM {interface}"),
        },
    );
    let scale = displays
        .outputs
        .get(&output.name())
        .map_or(1.0, |config| config.scale);
    let scale = if scale.fract() == 0.0 {
        Scale::Integer(scale as i32)
    } else {
        Scale::Fractional(scale)
    };
    output.set_preferred(mode);
    output.change_current_state(Some(mode), Some(Transform::Normal), Some(scale), None);
    output
}

fn initialize_head(
    manager: &mut BubbleDrmManager,
    renderer: &mut GlesRenderer,
    displays: &DisplaysConfig,
    disable_overlays: bool,
    connector: &connector::Info,
    crtc: crtc::Handle,
    mode: DrmMode,
) -> Result<DrmHead> {
    let output = prepare_output(connector, WlMode::from(mode), displays);
    let mut planes = manager
        .device()
        .planes(&crtc)
        .context("cannot query the CRTC planes")?;
    if disable_overlays {
        planes.overlay.clear();
    }
    let scanout = manager
        .initialize_output::<GlesRenderer, BubbleRenderElement>(
            crtc,
            mode,
            &[connector.handle()],
            &output,
            Some(planes),
            renderer,
            &DrmOutputRenderElements::new(),
        )
        .map_err(|error| anyhow!("cannot initialize DRM output {}: {error}", output.name()))?;
    Ok(DrmHead {
        output,
        scanout,
        crtc,
        connector: connector.handle(),
        mode,
        frame_pending: false,
    })
}

fn frame_interval(heads: &[DrmHead]) -> Duration {
    heads
        .iter()
        .filter_map(|head| head.output.current_mode())
        .filter(|mode| mode.refresh > 0)
        .map(|mode| Duration::from_secs_f64(1_000.0 / f64::from(mode.refresh)))
        .min()
        .unwrap_or(Duration::from_millis(16))
}

fn output_layout(
    displays: &DisplaysConfig,
    heads: &mut [DrmHead],
) -> Vec<(Output, Point<i32, Logical>)> {
    heads.sort_by_key(|head| {
        let name = head.output.name();
        (displays.primary.as_ref() != Some(&name), name)
    });
    let requested = |head: &DrmHead| {
        displays
            .outputs
            .get(&head.output.name())
            .and_then(|config| config.position)
            .map(|[x, y]| Point::from((x, y)))
    };
    let logical_size = |head: &DrmHead| {
        WlMode::from(head.mode)
            .size
            .to_f64()
            .to_logical(head.output.current_scale().fractional_scale())
            .to_i32_round()
    };
    let mut right = heads
        .iter()
        .filter_map(|head| Some(requested(head)?.x + logical_size(head).w))
        .max()
        .unwrap_or(0);
    let positions = heads
        .iter()
        .map(|head| {
            let size = logical_size(head);
            let location = requested(head).unwrap_or_else(|| {
                let point = (right, 0).into();
                right += size.w;
                point
            });
            Rectangle::new(location, size)
        })
        .collect::<Vec<_>>();
    let overlap = positions.iter().enumerate().any(|(index, bounds)| {
        positions[index + 1..]
            .iter()
            .any(|other| bounds.overlaps(*other))
    });
    if overlap {
        warn!("configured DRM output positions overlap; placing outputs side by side");
    }
    let mut x = 0;
    heads
        .iter()
        .zip(positions)
        .map(|(head, bounds)| {
            let location = if overlap { (x, 0).into() } else { bounds.loc };
            x += bounds.size.w;
            (head.output.clone(), location)
        })
        .collect()
}

pub fn run(config: Config, config_files: ConfigFiles) -> Result<()> {
    let managed_socket = if std::env::args().any(|argument| argument == "--managed-session") {
        let session_id = std::env::var("XDG_SESSION_ID").context("missing logind session ID")?;
        Some(crate::session_sockets::wayland_socket_name(&session_id)?)
    } else {
        None
    };
    run_drm(config, config_files, None, managed_socket.as_deref())
}

pub(crate) fn run_greeter(config: Config, greeter: crate::greeter::Greeter) -> Result<()> {
    run_drm(
        config,
        ConfigFiles::compositor(None, false),
        Some(greeter),
        None,
    )
}

fn run_drm(
    config: Config,
    config_files: ConfigFiles,
    greeter: Option<crate::greeter::Greeter>,
    managed_socket: Option<&str>,
) -> Result<()> {
    install_signal_handlers();
    let is_greeter = greeter.is_some();

    let (mut session, session_notifier) =
        LibSeatSession::new().context("cannot open a libseat session")?;
    let seat_name = session.seat();
    info!(seat = %seat_name, "starting the BubbleWM DRM backend");

    let display: Display<CompositorStateData> =
        Display::new().context("cannot create the Wayland display")?;
    let display_handle = display.handle();

    let socket_source = if is_greeter {
        None
    } else {
        // Publish the Wayland socket before any worker thread starts so that
        // clients spawned by the session inherit a usable environment.
        let source = match managed_socket {
            Some(name) => ListeningSocketSource::with_name(name),
            None => ListeningSocketSource::new_auto(),
        }
        .context("cannot create a Wayland socket")?;
        let socket_name = source.socket_name().to_string_lossy().into_owned();
        // SAFETY: no worker thread reads the environment before this point.
        unsafe {
            std::env::set_var("WAYLAND_DISPLAY", &socket_name);
            std::env::set_var("XDG_SESSION_TYPE", "wayland");
            std::env::set_var("XDG_CURRENT_DESKTOP", "BubbleWM");
            std::env::set_var("XDG_SESSION_DESKTOP", "BubbleWM");
        }
        info!(name = %socket_name, "listening on the Wayland socket");
        Some(source)
    };

    let device_path = find_primary_device(&seat_name)?;
    info!(path = %device_path.display(), "using DRM device");
    let node = DrmNode::from_path(&device_path).context("cannot identify the DRM node")?;

    let fd = session
        .open(
            &device_path,
            OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK,
        )
        .context("cannot open the DRM device through libseat")?;
    let fd = DrmDeviceFd::new(DeviceFd::from(fd));

    let (drm, drm_notifier) =
        DrmDevice::new(fd.clone(), true).context("cannot initialize the DRM device")?;
    let gbm = GbmDevice::new(fd).context("cannot initialize the GBM device")?;

    let egl_display = unsafe { EGLDisplay::new(gbm.clone()) }
        .context("cannot create an EGL display from the GBM device")?;
    let egl_context = EGLContext::new_with_priority(&egl_display, ContextPriority::High)
        .context("cannot create the EGL context")?;
    let mut renderer = unsafe { GlesRenderer::new(egl_context) }
        .context("cannot create the OpenGL ES renderer")?;

    let displays = config.displays.clone();
    let mut connectors = connected_outputs(&drm)?;
    if is_greeter {
        // Authentication UI uses the primary head. The desktop enables all
        // scanouts after taking ownership of the seat.
        connectors.truncate(1);
    }

    let allocator = GbmAllocator::new(
        gbm.clone(),
        GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
    );
    let exporter = GbmFramebufferExporter::new(gbm.clone(), Some(node));
    let render_formats: FormatSet = renderer
        .egl_context()
        .dmabuf_render_formats()
        .iter()
        .copied()
        .collect();
    let mut manager = DrmOutputManager::new(
        drm,
        allocator,
        exporter,
        Some(gbm),
        SUPPORTED_FORMATS.iter().copied(),
        render_formats,
    );

    // Overlay planes are known to break scanout on the NVIDIA proprietary driver.
    let disable_overlays = manager
        .device()
        .get_driver()
        .map(|driver| {
            let name = driver.name().to_string_lossy().to_lowercase();
            let description = driver.description().to_string_lossy().to_lowercase();
            name.contains("nvidia") || description.contains("nvidia")
        })
        .unwrap_or(false);

    let mut outputs = Vec::new();
    for (connector, crtc, mode) in connectors {
        match initialize_head(
            &mut manager,
            &mut renderer,
            &displays,
            disable_overlays,
            &connector,
            crtc,
            mode,
        ) {
            Ok(head) => outputs.push(head),
            Err(error) => warn!(%error, "cannot start a DRM output"),
        }
    }
    let layout = output_layout(&displays, &mut outputs);
    let frame_duration = frame_interval(&outputs);
    let primary = layout
        .first()
        .context("no connected display with a usable CRTC and mode")?
        .0
        .clone();
    let start_locked = (std::env::args().any(|argument| argument == "--locked")
        || std::env::var("BUBBLEWM_LOCKED").is_ok_and(|value| value == "1"))
        && config.lock.enabled;
    let mut compositor = CompositorStateData::create(
        &display_handle,
        config,
        config_files,
        primary,
        start_locked,
        greeter,
    )?;
    compositor.set_drm_outputs(&layout);
    compositor.enable_gpu_blur(true);
    compositor.update_shm_formats(renderer.shm_formats());

    let output_names = outputs
        .iter()
        .map(|head| head.output.name())
        .collect::<Vec<_>>()
        .join(",");

    let mut libinput =
        Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
    libinput
        .udev_assign_seat(&seat_name)
        .map_err(|()| anyhow!("cannot assign libinput to the seat"))?;

    let start_time = Instant::now();
    let backend = DrmBackend {
        _session: session,
        libinput,
        manager,
        outputs,
        displays,
        disable_overlays,
        renderer,
        render_scheduled: false,
        frame_duration,
        start_time,
        last_frame_callbacks: start_time,
        keyboards: Vec::new(),
    };

    let mut event_loop: EventLoop<'static, DrmState> =
        EventLoop::try_new().context("cannot create the DRM event loop")?;
    let handle = event_loop.handle();

    let (ipc_runtime, ipc_commands) = if is_greeter {
        (None, None)
    } else {
        let (runtime, commands) =
            IpcRuntime::start_default().context("cannot initialize BubbleWM IPC")?;
        (Some(runtime), Some(commands))
    };

    let mut state = DrmState {
        compositor,
        backend,
        handle: handle.clone(),
        ipc_commands,
    };

    // The greeter owns its input and screen. Only desktop sessions accept
    // Wayland clients or expose the desktop control socket.
    if let Some(socket_source) = socket_source {
        handle
            .insert_source(socket_source, |stream, _, data: &mut DrmState| {
                if let Err(error) = data.compositor.insert_client(stream) {
                    warn!(%error, "cannot register a Wayland client");
                }
            })
            .map_err(|error| anyhow!("cannot insert the Wayland socket source: {error}"))?;

        // Dispatch Wayland requests.
        handle
            .insert_source(
                Generic::new(display, Interest::READ, Mode::Level),
                |_, display, data: &mut DrmState| {
                    // SAFETY: the display is owned by this event source and is
                    // never dropped while the source is registered.
                    let display = unsafe { display.get_mut() };
                    match display.dispatch_clients(&mut data.compositor) {
                        Ok(_) => {
                            data.compositor.refresh();
                            data.request_redraw();
                        }
                        Err(error) => warn!(%error, "Wayland client dispatch failed"),
                    }
                    if let Err(error) = data.compositor.flush_clients() {
                        warn!(%error, "cannot flush Wayland clients");
                    }
                    Ok(PostAction::Continue)
                },
            )
            .map_err(|error| anyhow!("cannot insert the Wayland display source: {error}"))?;
    }

    // Vblank events drive frame completion and the next repaint.
    handle
        .insert_source(
            drm_notifier,
            |event, _metadata, data: &mut DrmState| match event {
                DrmEvent::VBlank(crtc) => data.frame_finished(crtc),
                DrmEvent::Error(error) => warn!(%error, "DRM device error"),
            },
        )
        .map_err(|error| anyhow!("cannot insert the DRM notifier source: {error}"))?;

    // Session pause/resume (VT switching, suspend).
    handle
        .insert_source(
            session_notifier,
            |event, _, data: &mut DrmState| match event {
                SessionEvent::PauseSession => {
                    info!("session paused");
                    data.backend.libinput.suspend();
                    data.backend.manager.pause();
                    for head in &mut data.backend.outputs {
                        head.frame_pending = false;
                    }
                }
                SessionEvent::ActivateSession => {
                    info!("session resumed");
                    if data.backend.libinput.resume().is_err() {
                        warn!("cannot resume libinput");
                    }
                    match data.backend.manager.activate(false) {
                        Ok(()) => {
                            for head in &mut data.backend.outputs {
                                head.frame_pending = false;
                            }
                            if data.ipc_commands.is_some() {
                                data.rescan_outputs();
                            }
                            data.request_redraw();
                        }
                        Err(error) => warn!(%error, "cannot activate the DRM device"),
                    }
                }
            },
        )
        .map_err(|error| anyhow!("cannot insert the session notifier source: {error}"))?;

    if !is_greeter {
        let device_id = std::fs::metadata(&device_path)?.rdev();
        let udev = UdevBackend::new(&seat_name).context("cannot monitor DRM connector changes")?;
        handle
            .insert_source(udev, move |event, _, data| {
                if let UdevEvent::Changed { device_id: changed } = event
                    && changed == device_id
                {
                    data.rescan_outputs();
                }
            })
            .map_err(|error| anyhow!("cannot register the DRM hotplug source: {error}"))?;
    }

    // Physical input.
    let libinput_backend = LibinputInputBackend::new(state.backend.libinput.clone());
    handle
        .insert_source(libinput_backend, |mut event, _, data: &mut DrmState| {
            if let InputEvent::DeviceAdded { device } = &mut event {
                if device.has_capability(DeviceCapability::Keyboard) {
                    if let Some(led_state) = data.compositor.keyboard_led_state() {
                        device.led_update(led_state.into());
                    }
                    data.backend.keyboards.push(device.clone());
                }
            } else if let InputEvent::DeviceRemoved { device } = &event {
                data.backend.keyboards.retain(|item| item != device);
            }

            data.compositor.process_input_event(event);
            // Input must reach clients even when the scene has no damage
            // and a redraw would not generate another vblank callback.
            if let Err(error) = data.compositor.flush_clients() {
                warn!(%error, "cannot flush Wayland clients");
            }
            data.request_redraw();
        })
        .map_err(|error| anyhow!("cannot insert the libinput source: {error}"))?;

    // Configuration reloads, notifications, idle policy and IPC.
    handle
        .insert_source(
            Timer::from_duration(Duration::from_millis(16)),
            |_, _, data: &mut DrmState| {
                data.tick();
                TimeoutAction::ToDuration(Duration::from_millis(16))
            },
        )
        .map_err(|error| anyhow!("cannot insert the housekeeping timer: {error}"))?;

    if is_greeter {
        info!(output = %output_names, "BubbleGreeter is ready");
    } else {
        info!(output = %output_names, "BubbleWM DRM compositor is ready");
    }
    state.request_redraw();

    let mut event_loop_error = None;
    loop {
        if shutdown_requested() || state.compositor.greeter_finished() {
            break;
        }

        match event_loop.dispatch(Some(Duration::from_millis(16)), &mut state) {
            Ok(()) => {}
            Err(error) if shutdown_requested() => {
                debug!(%error, "event loop interrupted during shutdown");
                break;
            }
            Err(error) => {
                error!(%error, "DRM event loop failed");
                event_loop_error = Some(error);
                break;
            }
        }
    }

    let greeter_outcome = state.compositor.greeter_outcome();
    drop(state);
    drop(event_loop);
    drop(ipc_runtime);
    info!("BubbleWM DRM backend stopped");
    if let Some(error) = event_loop_error {
        return Err(error).context("DRM event loop failed");
    }
    if let Some(result) = greeter_outcome {
        result.context("cannot submit the login attempt")?;
    }
    Ok(())
}
