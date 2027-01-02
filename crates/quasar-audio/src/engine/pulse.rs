//! Output through PulseAudio, or PipeWire's PulseAudio service, using the
//! system's `libpulse`, which is opened at run time.

use super::{AudioBackend, DeviceInfo, Opened, Playing, Shared, Start};
use crate::error::{AudioError, AudioResult};
use crate::layout::ChannelLayout;
use crate::{MAX_SAMPLE_RATE, MIN_SAMPLE_RATE};
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::{null, null_mut},
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

// Layouts and constants from the public headers of libpulse 0.9.16 and later,
// whose binary interface is stable.

const CHANNELS_MAX: usize = 32;
const SAMPLE_FLOAT32: c_int = if cfg!(target_endian = "little") { 5 } else { 6 };
const CONTEXT_NOAUTOSPAWN: c_int = 1;
const CONTEXT_READY: c_int = 4;
const CONTEXT_FAILED: c_int = 5;
const STREAM_READY: c_int = 2;
const STREAM_FAILED: c_int = 3;
const STREAM_ADJUST_LATENCY: c_int = 0x2000;
const OPERATION_RUNNING: c_int = 0;
const SEEK_RELATIVE: c_int = 0;

const FRONT_LEFT: c_int = 1;
const FRONT_RIGHT: c_int = 2;
const FRONT_CENTER: c_int = 3;
const REAR_LEFT: c_int = 5;
const REAR_RIGHT: c_int = 6;
const LFE: c_int = 7;
const SIDE_LEFT: c_int = 10;
const SIDE_RIGHT: c_int = 11;

#[repr(C)]
#[derive(Clone, Copy)]
struct SampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct ChannelMap {
    channels: u8,
    map: [c_int; CHANNELS_MAX],
}
#[repr(C)]
struct BufferAttributes {
    max_length: u32,
    target_length: u32,
    prebuffer: u32,
    minimum_request: u32,
    fragment_size: u32,
}
/// The start of `pa_sink_info`. The library allocates it, so what follows
/// need not be named.
#[repr(C)]
struct SinkInfo {
    name: *const c_char,
    index: u32,
    description: *const c_char,
    sample_spec: SampleSpec,
    channel_map: ChannelMap,
}
/// The start of `pa_server_info`.
#[repr(C)]
struct ServerInfo {
    user_name: *const c_char,
    host_name: *const c_char,
    server_version: *const c_char,
    server_name: *const c_char,
    sample_spec: SampleSpec,
    default_sink_name: *const c_char,
}

type Notify = unsafe extern "C" fn(*mut c_void, *mut c_void);
type Request = unsafe extern "C" fn(*mut c_void, usize, *mut c_void);
type OnSink = unsafe extern "C" fn(*mut c_void, *const SinkInfo, c_int, *mut c_void);
type OnServer = unsafe extern "C" fn(*mut c_void, *const ServerInfo, *mut c_void);

macro_rules! library {
    ($($name:ident: fn($($argument:ty),*) $(-> $result:ty)?;)*) => {
        /// The functions of `libpulse` used here. Contexts, streams and the
        /// other opaque objects are `*mut c_void`.
        struct Library {
            $($name: unsafe extern "C" fn($($argument),*) $(-> $result)?,)*
            _library: libloading::Library,
        }
        impl Library {
            fn load() -> Result<Self, libloading::Error> {
                // SAFETY: libpulse's initialisers have no preconditions, and
                // the signatures below are those of its public headers. The
                // library stays loaded as long as the functions.
                unsafe {
                    let library = libloading::Library::new("libpulse.so.0")?;
                    Ok(Self {
                        $($name: *library.get(concat!(stringify!($name), "\0").as_bytes())?,)*
                        _library: library,
                    })
                }
            }
        }
    };
}
library! {
    pa_threaded_mainloop_new: fn() -> *mut c_void;
    pa_threaded_mainloop_free: fn(*mut c_void);
    pa_threaded_mainloop_start: fn(*mut c_void) -> c_int;
    pa_threaded_mainloop_stop: fn(*mut c_void);
    pa_threaded_mainloop_lock: fn(*mut c_void);
    pa_threaded_mainloop_unlock: fn(*mut c_void);
    pa_threaded_mainloop_wait: fn(*mut c_void);
    pa_threaded_mainloop_signal: fn(*mut c_void, c_int);
    pa_threaded_mainloop_get_api: fn(*mut c_void) -> *mut c_void;
    pa_context_new: fn(*mut c_void, *const c_char) -> *mut c_void;
    pa_context_connect: fn(*mut c_void, *const c_char, c_int, *const c_void) -> c_int;
    pa_context_disconnect: fn(*mut c_void);
    pa_context_unref: fn(*mut c_void);
    pa_context_get_state: fn(*mut c_void) -> c_int;
    pa_context_set_state_callback: fn(*mut c_void, Option<Notify>, *mut c_void);
    pa_context_errno: fn(*mut c_void) -> c_int;
    pa_context_get_server_info: fn(*mut c_void, OnServer, *mut c_void) -> *mut c_void;
    pa_context_get_sink_info_list: fn(*mut c_void, OnSink, *mut c_void) -> *mut c_void;
    pa_operation_get_state: fn(*mut c_void) -> c_int;
    pa_operation_unref: fn(*mut c_void);
    pa_strerror: fn(c_int) -> *const c_char;
    pa_stream_new: fn(*mut c_void, *const c_char, *const SampleSpec, *const ChannelMap) -> *mut c_void;
    pa_stream_unref: fn(*mut c_void);
    pa_stream_get_state: fn(*mut c_void) -> c_int;
    pa_stream_get_device_name: fn(*mut c_void) -> *const c_char;
    pa_stream_set_state_callback: fn(*mut c_void, Option<Notify>, *mut c_void);
    pa_stream_set_moved_callback: fn(*mut c_void, Option<Notify>, *mut c_void);
    pa_stream_set_write_callback: fn(*mut c_void, Option<Request>, *mut c_void);
    pa_stream_connect_playback: fn(*mut c_void, *const c_char, *const BufferAttributes, c_int, *const c_void, *mut c_void) -> c_int;
    pa_stream_disconnect: fn(*mut c_void) -> c_int;
    pa_stream_begin_write: fn(*mut c_void, *mut *mut c_void, *mut usize) -> c_int;
    pa_stream_write: fn(*mut c_void, *const c_void, usize, *const c_void, i64, c_int) -> c_int;
}

fn library() -> AudioResult<&'static Library> {
    static LIBRARY: OnceLock<Result<Library, String>> = OnceLock::new();
    LIBRARY
        .get_or_init(|| Library::load().map_err(|error| error.to_string()))
        .as_ref()
        .map_err(|error| AudioError::Unsupported(format!("PulseAudio library: {error}")))
}

/// A copy of a C string, or an empty one for null.
///
/// # Safety
/// `text` must be null or a valid C string.
unsafe fn copied(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: by this function's own contract.
    unsafe { CStr::from_ptr(text) }
        .to_string_lossy()
        .into_owned()
}

/// A device with what is needed to open it.
#[derive(Clone)]
struct Sink {
    info: DeviceInfo,
    rate: u32,
    layout: ChannelLayout,
}

/// The mixer layout closest to the speakers in `map`.
fn layout(map: &ChannelMap) -> ChannelLayout {
    let positions = &map.map[..usize::from(map.channels).min(CHANNELS_MAX)];
    let has = |wanted: [c_int; 2]| wanted.iter().all(|position| positions.contains(position));
    let rear = has([REAR_LEFT, REAR_RIGHT]);
    let side = has([SIDE_LEFT, SIDE_RIGHT]);
    let center = has([FRONT_CENTER, LFE]);
    if positions.len() == 1 {
        ChannelLayout::Mono
    } else if !has([FRONT_LEFT, FRONT_RIGHT]) || !(rear || side) {
        ChannelLayout::Stereo
    } else if rear && side && center {
        ChannelLayout::Surround71
    } else if center {
        ChannelLayout::Surround51
    } else {
        ChannelLayout::Quad
    }
}

/// The server's names for the mixer's channels.
fn channel_map(layout: ChannelLayout) -> ChannelMap {
    let positions: &[c_int] = match layout {
        ChannelLayout::Mono => &[0],
        ChannelLayout::Stereo => &[FRONT_LEFT, FRONT_RIGHT],
        ChannelLayout::Quad => &[FRONT_LEFT, FRONT_RIGHT, REAR_LEFT, REAR_RIGHT],
        ChannelLayout::Surround51 | ChannelLayout::Surround71 => &[
            FRONT_LEFT,
            FRONT_RIGHT,
            FRONT_CENTER,
            LFE,
            REAR_LEFT,
            REAR_RIGHT,
            SIDE_LEFT,
            SIDE_RIGHT,
        ][..layout.channels()],
    };
    let mut map = [0; CHANNELS_MAX];
    map[..positions.len()].copy_from_slice(positions);
    ChannelMap {
        channels: positions.len() as u8,
        map,
    }
}

/// A connection to the sound server, with the thread that serves it.
struct Client {
    library: &'static Library,
    mainloop: *mut c_void,
    context: *mut c_void,
}
// SAFETY: the threaded main loop may be used from any thread that holds its
// lock, and every use of the pointers takes it (`Locked`).
unsafe impl Send for Client {}

/// Holds a client's lock: its callbacks do not run meanwhile.
struct Locked<'a>(&'a Client);
impl Drop for Locked<'_> {
    fn drop(&mut self) {
        // SAFETY: the lock was taken by `Client::lock` on this thread.
        unsafe { (self.0.library.pa_threaded_mainloop_unlock)(self.0.mainloop) }
    }
}
impl Locked<'_> {
    /// Waits, letting callbacks run, until one signals.
    fn wait(&self) {
        // SAFETY: the lock is held, and callbacks signal after every change.
        unsafe { (self.0.library.pa_threaded_mainloop_wait)(self.0.mainloop) }
    }
    fn error(&self, doing: &str) -> AudioError {
        // SAFETY: the context lives as long as the client, and `pa_strerror`
        // returns a static string.
        let reason = unsafe {
            copied((self.0.library.pa_strerror)((self
                .0
                .library
                .pa_context_errno)(
                self.0.context
            )))
        };
        AudioError::Device(format!("PulseAudio, {doing}: {reason}"))
    }
}

/// Wakes `Locked::wait`. `mainloop` is the client's main loop.
unsafe extern "C" fn wake(_: *mut c_void, mainloop: *mut c_void) {
    if let Ok(library) = library() {
        // SAFETY: called on the main loop's thread, which holds its lock.
        unsafe { (library.pa_threaded_mainloop_signal)(mainloop, 0) }
    }
}

impl Client {
    fn connect() -> AudioResult<Self> {
        let library = library()?;
        let failed = || AudioError::Device("PulseAudio: out of memory".into());
        let program = std::env::current_exe()
            .ok()
            .and_then(|path| Some(path.file_stem()?.to_string_lossy().into_owned()))
            .and_then(|name| CString::new(name).ok())
            .unwrap_or_else(|| c"Game".into());
        // SAFETY: the calls follow the library's documented order, on a main
        // loop no other thread knows yet, and null results are checked.
        // From here on `Drop` releases what was made.
        let client = unsafe {
            let mainloop = (library.pa_threaded_mainloop_new)();
            if mainloop.is_null() {
                return Err(failed());
            }
            let context = (library.pa_context_new)(
                (library.pa_threaded_mainloop_get_api)(mainloop),
                program.as_ptr(),
            );
            if context.is_null() {
                (library.pa_threaded_mainloop_free)(mainloop);
                return Err(failed());
            }
            (library.pa_context_set_state_callback)(context, Some(wake), mainloop);
            Self {
                library,
                mainloop,
                context,
            }
        };
        let locked = client.lock();
        // SAFETY: the context is new and the lock is held. The main loop's
        // thread waits for the lock until `wait`.
        unsafe {
            if (library.pa_context_connect)(client.context, null(), CONTEXT_NOAUTOSPAWN, null()) < 0
                || (library.pa_threaded_mainloop_start)(client.mainloop) < 0
            {
                return Err(locked.error("connecting"));
            }
        }
        loop {
            match client.state() {
                CONTEXT_READY => break,
                state if state >= CONTEXT_FAILED => return Err(locked.error("connecting")),
                _ => locked.wait(),
            }
        }
        drop(locked);
        Ok(client)
    }
    fn lock(&self) -> Locked<'_> {
        // SAFETY: the main loop lives as long as the client, and no caller
        // is on the main loop's own thread.
        unsafe { (self.library.pa_threaded_mainloop_lock)(self.mainloop) };
        Locked(self)
    }
    /// The connection's state. Call with the lock held.
    fn state(&self) -> c_int {
        // SAFETY: the context lives as long as the client.
        unsafe { (self.library.pa_context_get_state)(self.context) }
    }

    /// Runs a query whose callback writes to `answer` and signals.
    fn query<T>(
        &self,
        doing: &str,
        answer: &mut Answer<T>,
        start: impl FnOnce(*mut c_void, *mut c_void) -> *mut c_void,
    ) -> AudioResult<()> {
        let locked = self.lock();
        let operation = start(self.context, std::ptr::from_mut(answer).cast());
        if operation.is_null() {
            return Err(locked.error(doing));
        }
        // SAFETY: the operation is ours until the unref. It ends when its
        // answer is complete or the connection fails, and both signal.
        // `answer` is not touched here before then.
        unsafe {
            while (self.library.pa_operation_get_state)(operation) == OPERATION_RUNNING {
                locked.wait();
            }
            (self.library.pa_operation_unref)(operation);
        }
        if self.state() == CONTEXT_READY {
            Ok(())
        } else {
            Err(locked.error(doing))
        }
    }

    /// Every output, the default one marked.
    fn sinks(&self) -> AudioResult<Vec<Sink>> {
        unsafe extern "C" fn on_server(
            _: *mut c_void,
            server: *const ServerInfo,
            answer: *mut c_void,
        ) {
            // SAFETY: `answer` is the one `query` passed and waits for, and
            // `server` is null or valid during the call.
            unsafe {
                let answer = &mut *answer.cast::<Answer<String>>();
                if let Some(server) = server.as_ref() {
                    answer.value = copied(server.default_sink_name);
                }
                wake(null_mut(), answer.mainloop);
            }
        }
        unsafe extern "C" fn on_sink(
            _: *mut c_void,
            sink: *const SinkInfo,
            _end: c_int,
            answer: *mut c_void,
        ) {
            // SAFETY: as in `on_server`.
            unsafe {
                let answer = &mut *answer.cast::<Answer<Vec<Sink>>>();
                if let Some(sink) = sink.as_ref() {
                    let id = copied(sink.name);
                    let name = copied(sink.description);
                    answer.value.push(Sink {
                        info: DeviceInfo {
                            name: if name.is_empty() { id.clone() } else { name },
                            id,
                            is_default: false,
                        },
                        rate: sink.sample_spec.rate,
                        layout: layout(&sink.channel_map),
                    });
                }
                wake(null_mut(), answer.mainloop);
            }
        }
        let mut default = self.answer(String::new());
        self.query("asking for the default", &mut default, |context, answer| {
            // SAFETY: `query` holds the lock and keeps `answer` alive.
            unsafe { (self.library.pa_context_get_server_info)(context, on_server, answer) }
        })?;
        let mut sinks = self.answer(Vec::<Sink>::new());
        self.query("listing devices", &mut sinks, |context, answer| {
            // SAFETY: as above.
            unsafe { (self.library.pa_context_get_sink_info_list)(context, on_sink, answer) }
        })?;
        let mut sinks = sinks.value;
        for sink in &mut sinks {
            sink.info.is_default = sink.info.id == default.value;
        }
        Ok(sinks)
    }
    fn answer<T>(&self, value: T) -> Answer<T> {
        Answer {
            value,
            mainloop: self.mainloop,
        }
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        let library = self.library;
        let locked = self.lock();
        // SAFETY: nothing else uses the context, and without a callback the
        // disconnect cannot reach one. The main loop is stopped without its
        // lock, as it must be, and freed last.
        unsafe {
            (library.pa_context_set_state_callback)(self.context, None, null_mut());
            (library.pa_context_disconnect)(self.context);
            (library.pa_context_unref)(self.context);
            drop(locked);
            (library.pa_threaded_mainloop_stop)(self.mainloop);
            (library.pa_threaded_mainloop_free)(self.mainloop);
        }
    }
}
/// What a query's callback fills in.
struct Answer<T> {
    value: T,
    mainloop: *mut c_void,
}

/// The outputs, over one connection that is kept for the next question.
fn sinks() -> AudioResult<Vec<Sink>> {
    static CLIENT: Mutex<Option<Client>> = Mutex::new(None);
    let mut client = CLIENT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(connected) = &*client
        && let Ok(sinks) = connected.sinks()
    {
        return Ok(sinks);
    }
    // The first question, or the server was restarted.
    *client = None;
    let connected = Client::connect()?;
    let sinks = connected.sinks()?;
    *client = Some(connected);
    Ok(sinks)
}

pub(super) fn devices() -> AudioResult<Vec<DeviceInfo>> {
    Ok(sinks()?.into_iter().map(|sink| sink.info).collect())
}

pub(super) fn default_device() -> AudioResult<Option<DeviceInfo>> {
    Ok(devices()?.into_iter().find(|device| device.is_default))
}

/// An open stream.
pub(super) struct Stream {
    client: Client,
    stream: *mut c_void,
    /// The callbacks' data, freed after the stream and its thread.
    callback: *mut Callback,
}
struct Callback {
    library: &'static Library,
    mainloop: *mut c_void,
    playing: Playing,
}

pub(super) fn open(
    device_name: Option<&str>,
    start: &Start<'_>,
) -> AudioResult<(Stream, Arc<Shared>)> {
    let client = Client::connect()?;
    let sinks = client.sinks()?;
    let sink = match device_name {
        Some(name) => sinks
            .iter()
            .find(|sink| sink.info.id == name)
            .or_else(|| sinks.iter().find(|sink| sink.info.name == name))
            .ok_or(AudioError::NotFound)?,
        None => sinks
            .iter()
            .find(|sink| sink.info.is_default)
            .or(sinks.first())
            .ok_or(AudioError::NoDevice)?,
    };
    let sample_rate = start
        .config
        .sample_rate
        .unwrap_or(sink.rate.clamp(MIN_SAMPLE_RATE, MAX_SAMPLE_RATE));
    let layout = match start.config.channels {
        Some(channels) => ChannelLayout::require(channels)?,
        None => sink.layout,
    };
    let channels = layout.channels();
    // 40 ms unless the game says otherwise, refilled a quarter at a time.
    let frame_bytes = (channels * size_of::<f32>()) as u32;
    let frames = start.config.buffer_frames.unwrap_or(sample_rate / 25);
    let target_length = frames.saturating_mul(frame_bytes);
    let attributes = BufferAttributes {
        max_length: u32::MAX,
        target_length,
        prebuffer: u32::MAX,
        minimum_request: (frames / 4).max(1).saturating_mul(frame_bytes),
        fragment_size: u32::MAX,
    };
    let (playing, shared) = start.begin(Opened {
        backend: AudioBackend::Pulse,
        device: sink.info.clone(),
        sample_rate,
        channels: channels as u16,
        buffer_frames: Some(frames),
    })?;
    // Without a name the server chooses, and moves the stream when the
    // default changes.
    let device = match device_name {
        Some(_) => Some(
            CString::new(sink.info.id.as_str())
                .map_err(|_| AudioError::Device("PulseAudio device name".into()))?,
        ),
        None => None,
    };
    let spec = SampleSpec {
        format: SAMPLE_FLOAT32,
        rate: sample_rate,
        channels: channels as u8,
    };
    let library = client.library;
    let callback = Box::into_raw(Box::new(Callback {
        library,
        mainloop: client.mainloop,
        playing,
    }));
    let mut opened = Stream {
        client,
        stream: null_mut(),
        callback,
    };
    let locked = opened.client.lock();
    // SAFETY: the lock is held and the context is ready. The specification,
    // map, attributes and names outlive the calls, which copy them. The
    // callback data lives until `Stream` is dropped, which stops the
    // callbacks first.
    let stream = unsafe {
        let stream = (library.pa_stream_new)(
            opened.client.context,
            c"Playback".as_ptr(),
            &spec,
            &channel_map(layout),
        );
        if stream.is_null() {
            return Err(locked.error("creating a stream"));
        }
        let data = callback.cast();
        (library.pa_stream_set_state_callback)(stream, Some(on_state), data);
        (library.pa_stream_set_moved_callback)(stream, Some(on_moved), data);
        (library.pa_stream_set_write_callback)(stream, Some(on_write), data);
        let started = (library.pa_stream_connect_playback)(
            stream,
            device.as_ref().map_or(null(), |device| device.as_ptr()),
            &attributes,
            STREAM_ADJUST_LATENCY,
            null(),
            null_mut(),
        ) >= 0;
        let ready = started
            && loop {
                match (library.pa_stream_get_state)(stream) {
                    STREAM_READY => break true,
                    state if state >= STREAM_FAILED => break false,
                    _ => locked.wait(),
                }
            };
        if !ready {
            let error = locked.error("opening a stream");
            release(library, stream);
            return Err(error);
        }
        // Where the server put it, which can differ from its default.
        on_moved(stream, data);
        stream
    };
    drop(locked);
    opened.stream = stream;
    Ok((opened, shared))
}

/// Ends a stream and its callbacks.
///
/// # Safety
/// The main loop's lock must be held, and `stream` not be used afterwards.
unsafe fn release(library: &Library, stream: *mut c_void) {
    // SAFETY: by this function's own contract.
    unsafe {
        (library.pa_stream_set_state_callback)(stream, None, null_mut());
        (library.pa_stream_set_moved_callback)(stream, None, null_mut());
        (library.pa_stream_set_write_callback)(stream, None, null_mut());
        (library.pa_stream_disconnect)(stream);
        (library.pa_stream_unref)(stream);
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let locked = self.client.lock();
        // SAFETY: the lock is held, so no callback runs, and after `release`
        // none starts. Only then is their data freed.
        unsafe {
            if !self.stream.is_null() {
                release(self.client.library, self.stream);
            }
            drop(Box::from_raw(self.callback));
        }
        drop(locked);
    }
}

unsafe extern "C" fn on_state(stream: *mut c_void, data: *mut c_void) {
    // SAFETY: `data` is the stream's `Callback`, alive while callbacks are
    // set, and they run one at a time on the main loop's thread.
    unsafe {
        let callback = &mut *data.cast::<Callback>();
        if (callback.library.pa_stream_get_state)(stream) >= STREAM_FAILED {
            callback
                .playing
                .shared
                .lose_device("PulseAudio ended the stream".into());
        }
        wake(stream, callback.mainloop);
    }
}

unsafe extern "C" fn on_moved(stream: *mut c_void, data: *mut c_void) {
    // SAFETY: as in `on_state`. The name is valid during the call.
    unsafe {
        let callback = &mut *data.cast::<Callback>();
        let device = copied((callback.library.pa_stream_get_device_name)(stream));
        *callback
            .playing
            .shared
            .current
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = device;
    }
}

unsafe extern "C" fn on_write(stream: *mut c_void, bytes: usize, data: *mut c_void) {
    // SAFETY: as in `on_state`.
    let callback = unsafe { &mut *data.cast::<Callback>() };
    // A panic, for example in a game's spatial model, must not unwind into C.
    let result = catch_unwind(AssertUnwindSafe(|| {
        let frame = usize::from(callback.playing.shared.channels) * size_of::<f32>();
        callback.playing.begin(bytes / frame);
        let mut left = bytes / frame * frame;
        while left > 0 {
            let mut buffer = null_mut();
            let mut size = left;
            // SAFETY: the library lends `size` writable bytes until
            // `pa_stream_write`, aligned for any sample format. Zeroing them
            // makes them valid `f32`s.
            unsafe {
                if (callback.library.pa_stream_begin_write)(stream, &mut buffer, &mut size) < 0
                    || buffer.is_null()
                {
                    break;
                }
                size = size.min(left) / frame * frame;
                if size == 0 {
                    break;
                }
                buffer.cast::<u8>().write_bytes(0, size);
                let samples =
                    std::slice::from_raw_parts_mut(buffer.cast::<f32>(), size / size_of::<f32>());
                callback.playing.render(samples);
                if (callback.library.pa_stream_write)(
                    stream,
                    buffer,
                    size,
                    null(),
                    0,
                    SEEK_RELATIVE,
                ) < 0
                {
                    break;
                }
            }
            left -= size;
        }
        callback.playing.end();
    }));
    if result.is_err() {
        callback
            .playing
            .shared
            .lose_device("the audio callback panicked".into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_survive_the_servers_channel_maps() {
        for channels in [1, 2, 4, 6, 8] {
            let wanted = ChannelLayout::from_channels(channels).unwrap();
            let map = channel_map(wanted);
            assert_eq!(u16::from(map.channels), channels);
            assert_eq!(layout(&map), wanted);
        }
        let map = |positions: &[c_int]| {
            let mut map = [0; CHANNELS_MAX];
            map[..positions.len()].copy_from_slice(positions);
            layout(&ChannelMap {
                channels: positions.len() as u8,
                map,
            })
        };
        // 5.1 with side speakers, 2.1, and numbered channels without places.
        let side = [
            FRONT_LEFT,
            FRONT_RIGHT,
            FRONT_CENTER,
            LFE,
            SIDE_LEFT,
            SIDE_RIGHT,
        ];
        assert_eq!(map(&side), ChannelLayout::Surround51);
        assert_eq!(map(&[FRONT_LEFT, FRONT_RIGHT, LFE]), ChannelLayout::Stereo);
        assert_eq!(
            map(&[12, 13, 14, 15, 16, 17, 18, 19]),
            ChannelLayout::Stereo
        );
    }
}
