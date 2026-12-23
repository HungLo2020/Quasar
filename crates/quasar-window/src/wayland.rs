//! What winit leaves out on Wayland: files dragged onto the window, and
//! bringing the window forward with another launch's token.
//!
//! winit owns the connection and only wakes for its own objects. A thread
//! listens on the same connection with an event queue of its own, passes on
//! what happens to dragged files, and wakes winit with a redraw.
use quasar_input::InputState;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    io::{PipeReader, PipeWriter, Read},
    os::fd::AsFd,
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
    backend::{Backend, ObjectId},
    delegate_noop, event_created_child,
    globals::{GlobalList, GlobalListContents, registry_queue_init},
    protocol::{
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::{DndAction, WlDataDeviceManager},
        wl_data_offer::{self, WlDataOffer},
        wl_registry::{self, WlRegistry},
        wl_seat::{self, WlSeat},
        wl_surface::WlSurface,
    },
};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;
use winit::window::Window;

/// How dragged files are described: one `file://` address a line.
const FILES: &str = "text/uri-list";
/// A list of files longer than this is cut.
const LONGEST: usize = 4 * 1024 * 1024;
/// How long the other program may take to name its files.
const PATIENCE: Duration = Duration::from_secs(3);

/// What happened to dragged files, with positions in logical pixels.
enum Drag {
    Over(Vec<PathBuf>, (f64, f64)),
    Moved((f64, f64)),
    Left,
    Dropped,
}

pub(crate) struct Wayland {
    connection: Connection,
    surface: WlSurface,
    activation: Option<XdgActivationV1>,
    drags: Receiver<Drag>,
    /// The files over the window now.
    over: Vec<PathBuf>,
    listener: Option<JoinHandle<()>>,
    /// Closing this ends the listener.
    stop: Option<PipeWriter>,
    /// Keeps winit's display open. Last, so that it outlives every other field.
    _window: Arc<Window>,
}

impl Wayland {
    /// `None` when the window is not on Wayland.
    pub fn attach(window: &Arc<Window>) -> Option<Self> {
        let RawDisplayHandle::Wayland(display) = window.display_handle().ok()?.as_raw() else {
            return None;
        };
        let RawWindowHandle::Wayland(handle) = window.window_handle().ok()?.as_raw() else {
            return None;
        };
        // SAFETY: every winit window holds its display open, also after the
        // event loop is gone, and this value keeps the window until the thread
        // has ended and all that uses the display is dropped.
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let connection = Connection::from_backend(backend);
        // SAFETY: the pointer is the window's own live `wl_surface`.
        let id =
            unsafe { ObjectId::from_ptr(WlSurface::interface(), handle.surface.as_ptr().cast()) }
                .ok()?;
        let surface = WlSurface::from_id(&connection, id).ok()?;
        let (globals, queue) = registry_queue_init::<State>(&connection).ok()?;
        let activation = globals.bind(&queue.handle(), 1..=1, ()).ok();
        let (send, drags) = channel();
        let mut wayland = Self {
            connection: connection.clone(),
            surface: surface.clone(),
            activation,
            drags,
            over: Vec::new(),
            listener: None,
            stop: None,
            _window: window.clone(),
        };
        let devices = data_devices(&globals, &queue.handle());
        if !devices.is_empty() && connection.flush().is_ok() {
            let state = State {
                surface: surface.id(),
                offer: None,
                drag: None,
                send,
                changed: false,
            };
            let (stopped, stop) = std::io::pipe().ok()?;
            let window = window.clone();
            wayland.stop = Some(stop);
            wayland.listener = std::thread::Builder::new()
                .name("wayland file drags".into())
                .spawn(move || {
                    listen(&connection, queue, state, &stopped, &window);
                    for device in devices {
                        device.release();
                    }
                    let _ = connection.flush();
                })
                .ok();
        }
        Some(wayland)
    }

    /// Asks the compositor to bring the window forward. False when it knows
    /// no such request.
    pub fn activate(&self, token: &str) -> bool {
        let Some(activation) = &self.activation else {
            return false;
        };
        activation.activate(token.to_owned(), &self.surface);
        self.connection.flush().is_ok()
    }

    /// Tells `input` what has happened to files over the window since the
    /// last call.
    pub fn follow_files(&mut self, scale: f64, input: &mut InputState) {
        for drag in self.drags.try_iter() {
            match drag {
                Drag::Over(paths, (x, y)) => {
                    input.files_left();
                    input.cursor_moved(x * scale, y * scale);
                    for path in &paths {
                        input.hover_file(path);
                    }
                    self.over = paths;
                }
                Drag::Moved((x, y)) => input.cursor_moved(x * scale, y * scale),
                Drag::Left => {
                    self.over.clear();
                    input.files_left();
                    input.cursor_left();
                }
                Drag::Dropped => {
                    for path in self.over.drain(..) {
                        input.drop_file(path);
                    }
                }
            }
        }
    }
}

impl Drop for Wayland {
    fn drop(&mut self) {
        self.stop = None;
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
    }
}

/// One data device for each seat; none on a compositor too old to offer the
/// choice between copying and moving.
fn data_devices(globals: &GlobalList, queue: &QueueHandle<State>) -> Vec<WlDataDevice> {
    let Ok(manager) = globals.bind::<WlDataDeviceManager, _, _>(queue, 3..=3, ()) else {
        return Vec::new();
    };
    globals
        .contents()
        .clone_list()
        .into_iter()
        .filter(|global| global.interface == WlSeat::interface().name)
        .map(|global| {
            let seat: WlSeat = globals.registry().bind(global.name, 1, queue, ());
            manager.get_data_device(&seat, queue, ())
        })
        .collect()
}

/// Dispatches the queue until `stopped` closes or the connection ends.
fn listen(
    connection: &Connection,
    mut queue: EventQueue<State>,
    mut state: State,
    stopped: &PipeReader,
    window: &Window,
) {
    loop {
        if queue.dispatch_pending(&mut state).is_err() {
            return;
        }
        if std::mem::take(&mut state.changed) {
            window.request_redraw();
        }
        let _ = connection.flush();
        // Other events are waiting when there is no guard.
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let mut waiting = [
            PollFd::from_borrowed_fd(guard.connection_fd(), PollFlags::IN),
            PollFd::new(stopped, PollFlags::IN),
        ];
        let polled = poll(&mut waiting, None);
        let [display, stop] = waiting.map(|fd| !fd.revents().is_empty());
        if stop || !matches!(polled, Ok(_) | Err(rustix::io::Errno::INTR)) {
            return;
        }
        if display && let Err(wayland_client::backend::WaylandError::Protocol(_)) = guard.read() {
            return;
        }
    }
}

struct State {
    surface: ObjectId,
    /// The offer being described, and whether it is of files.
    offer: Option<(WlDataOffer, bool)>,
    /// Files over this window.
    drag: Option<WlDataOffer>,
    send: Sender<Drag>,
    changed: bool,
}

impl State {
    fn tell(&mut self, drag: Drag) {
        self.changed |= self.send.send(drag).is_ok();
    }
}

/// Asks the other program which files it offers.
fn files_of(offer: &WlDataOffer, connection: &Connection) -> Option<Vec<PathBuf>> {
    let (mut from, to) = std::io::pipe().ok()?;
    offer.receive(FILES.to_owned(), to.as_fd());
    connection.flush().ok()?;
    // The pipe ends when the other program closes the only end left open.
    drop(to);
    let deadline = Instant::now() + PATIENCE;
    let mut text = Vec::new();
    let mut part = [0; 4096];
    while text.len() < LONGEST {
        let left = deadline.checked_duration_since(Instant::now())?;
        let left = Timespec::try_from(left).ok()?;
        if poll(&mut [PollFd::new(&from, PollFlags::IN)], Some(&left)) == Ok(0) {
            return None;
        }
        match from.read(&mut part).ok()? {
            0 => break,
            count => text.extend_from_slice(&part[..count]),
        }
    }
    Some(crate::files::paths_in(&text)).filter(|paths| !paths.is_empty())
}

impl Dispatch<WlDataDevice, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        (): &(),
        connection: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_data_device::Event;
        match event {
            Event::DataOffer { id } => {
                if let Some((unused, _)) = state.offer.replace((id, false)) {
                    unused.destroy();
                }
            }
            // The clipboard belongs to `quasar_window::clipboard`.
            Event::Selection { .. } => {
                if let Some((offer, _)) = state.offer.take() {
                    offer.destroy();
                }
            }
            Event::Enter {
                serial,
                surface,
                x,
                y,
                ..
            } => {
                let Some((offer, has_files)) = state.offer.take() else {
                    return;
                };
                // Every window of the program hears of every drag.
                if surface.id() != state.surface {
                    offer.destroy();
                    return;
                }
                let paths = has_files.then(|| files_of(&offer, connection)).flatten();
                let Some(paths) = paths else {
                    offer.accept(serial, None);
                    offer.destroy();
                    return;
                };
                offer.accept(serial, Some(FILES.to_owned()));
                offer.set_actions(DndAction::Copy, DndAction::Copy);
                state.tell(Drag::Over(paths, (x, y)));
                if let Some(old) = state.drag.replace(offer) {
                    old.destroy();
                }
            }
            Event::Motion { x, y, .. } if state.drag.is_some() => {
                state.tell(Drag::Moved((x, y)));
            }
            Event::Leave => {
                if let Some(offer) = state.drag.take() {
                    offer.destroy();
                    state.tell(Drag::Left);
                }
            }
            Event::Drop => {
                if let Some(offer) = state.drag.take() {
                    offer.finish();
                    offer.destroy();
                    state.tell(Drag::Dropped);
                }
            }
            _ => {}
        }
    }

    event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
    ]);
}

impl Dispatch<WlDataOffer, ()> for State {
    fn event(
        state: &mut Self,
        offer: &WlDataOffer,
        event: wl_data_offer::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event
            && let Some((described, has_files)) = &mut state.offer
            && described == offer
        {
            *has_files |= mime_type == FILES;
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: wl_seat::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(State: ignore WlDataDeviceManager);
delegate_noop!(State: ignore XdgActivationV1);
