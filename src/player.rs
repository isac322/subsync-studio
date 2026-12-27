use crate::model::{Cue, Tools};
use anyhow::{Context, Result, anyhow, bail};
use libloading::Library;
use std::borrow::Cow;
use std::ffi::{CStr, CString, c_char, c_int, c_ulong, c_void};
use std::path::Path;
use std::ptr;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, TryLockError};
use std::thread;

const WIDTH: u32 = 800;
const HEIGHT: u32 = 450;
const STRIDE: usize = WIDTH as usize * 4;
const PIXEL_BYTES: usize = STRIDE * HEIGHT as usize;
const RENDER_ALIGNMENT: usize = 64;
const DECODER_PENDING: &str = "확인 중";

type Frame = (Vec<u8>, u32, u32);
type Decoder = Cow<'static, str>;

#[derive(Default)]
struct Snapshot {
    frame: Option<Frame>,
    error: Option<anyhow::Error>,
    decoder: Option<Decoder>,
    position: f64,
    playing: bool,
    ended: bool,
    /// The latest play and seek requests this state reflects.
    plays: u64,
    seeks: u64,
}

/// Play and seek requests carry a number that the worker reports back once they take effect.
#[derive(Clone, Copy)]
enum Control {
    Play(bool, u64),
    Seek(f64, u64),
    Volume(f64),
    Delay(f64),
}

#[derive(Default)]
struct Controls {
    play: Option<Control>,
    seek: Option<Control>,
    volume: Option<f64>,
    delay: Option<f64>,
}

impl Controls {
    fn set(&mut self, control: Control) {
        match control {
            Control::Play(..) => self.play = Some(control),
            Control::Seek(..) => self.seek = Some(control),
            Control::Volume(value) => self.volume = Some(value),
            Control::Delay(value) => self.delay = Some(value),
        }
    }

    fn take_ready(&mut self, busy: u64) -> impl Iterator<Item = Control> + use<> {
        [
            (busy & Request::Volume.bit() == 0)
                .then(|| self.volume.take().map(Control::Volume))
                .flatten(),
            (busy & Request::Delay.bit() == 0)
                .then(|| self.delay.take().map(Control::Delay))
                .flatten(),
            (busy & Request::Seek.bit() == 0)
                .then(|| self.seek.take())
                .flatten(),
            (busy & Request::Pause.bit() == 0)
                .then(|| self.play.take())
                .flatten(),
        ]
        .into_iter()
        .flatten()
    }
}

type Mailbox = Mutex<Option<Controls>>;

pub struct Player {
    controls: Arc<Mailbox>,
    wake: Arc<SyncSender<()>>,
    latest: Arc<Mutex<Snapshot>>,
    decoder: Decoder,
    position: f64,
    playing: bool,
    ended: bool,
    plays: u64,
    seeks: u64,
}

impl Player {
    pub fn new(video: &Path, subtitle: &[Cue], audio: usize, tools: &Tools) -> Result<Self> {
        Self::open(video, subtitle, audio, &tools.mpv, None)
    }

    fn open(
        video: &Path,
        subtitle: &[Cue],
        audio: usize,
        library: &str,
        audio_output: Option<&'static CStr>,
    ) -> Result<Self> {
        let video = path_arg(video)?;
        // libmpv consumes the SRT bytes after memory:// directly, without a filesystem path.
        let subtitle = crate::media::preview_stream(subtitle)?;
        let audio = audio
            .checked_add(1)
            .context("음성 트랙 번호가 올바르지 않습니다.")?;
        let library = library.to_owned();
        let controls = Arc::new(Mutex::new(Some(Controls::default())));
        let input = controls.clone();
        let (wake, updates) = mpsc::sync_channel(1);
        let wake = Arc::new(wake);
        let latest = Arc::new(Mutex::new(Snapshot::default()));
        let worker_state = Arc::clone(&latest);
        let worker_wake = wake.clone();
        thread::Builder::new()
            .name("preview-mpv".into())
            .spawn(move || {
                let result = (|| {
                    if input.lock().unwrap().is_none() {
                        return Ok(());
                    }
                    let core = Core::new(Api::load(&library)?, audio, audio_output, worker_wake)?;
                    if input.lock().unwrap().is_none() {
                        return Ok(());
                    }
                    core.command([c"loadfile", &video, c"replace"], Request::Load)?;
                    core.run(&subtitle, &input, updates, &worker_state)
                })();
                if let Err(error) = result {
                    let mut state = worker_state.lock().unwrap();
                    state.error = Some(error);
                    state.playing = false;
                }
            })
            .context("미리 보기 스레드를 시작하지 못했습니다.")?;
        Ok(Self {
            controls,
            wake,
            latest,
            decoder: Cow::Borrowed(DECODER_PENDING),
            position: 0.0,
            playing: false,
            ended: false,
            plays: 0,
            seeks: 0,
        })
    }

    pub fn play(&mut self, playing: bool) {
        self.plays += 1;
        self.playing = playing;
        self.send(Control::Play(playing, self.plays));
    }

    pub fn seek(&mut self, seconds: f64) {
        if seconds.is_finite() {
            self.seeks += 1;
            self.position = seconds.max(0.0);
            self.ended = false;
            self.send(Control::Seek(self.position, self.seeks));
        }
    }

    pub fn volume(&mut self, percent: f64) {
        if percent.is_finite() {
            self.send(Control::Volume(percent.clamp(0.0, 100.0)));
        }
    }

    pub fn delay(&mut self, seconds: f64) {
        if seconds.is_finite() {
            self.send(Control::Delay(seconds));
        }
    }

    pub fn tick(&mut self) -> Result<Option<Frame>> {
        match self.latest.try_lock() {
            Ok(mut latest) => {
                // Until a request takes effect, keep showing what was asked for. Otherwise the
                // next relative seek or toggle would start from the old state.
                if latest.seeks == self.seeks {
                    self.position = latest.position;
                    self.ended = latest.ended;
                }
                if latest.plays == self.plays {
                    self.playing = latest.playing;
                }
                if let Some(decoder) = latest.decoder.take() {
                    self.decoder = decoder;
                }
                if let Some(error) = latest.error.take() {
                    return Err(error);
                }
                Ok(latest.frame.take())
            }
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Poisoned(_)) => bail!("미리 보기 상태를 읽지 못했습니다."),
        }
    }

    pub fn position(&self) -> f64 {
        self.position
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    pub fn decoder(&self) -> &str {
        &self.decoder
    }

    fn send(&self, control: Control) {
        if let Some(controls) = self.controls.lock().unwrap().as_mut() {
            controls.set(control);
            let _ = self.wake.try_send(());
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.controls.lock().unwrap().take();
        let _ = self.wake.try_send(());
    }
}

fn path_arg(path: &Path) -> Result<CString> {
    let path = std::path::absolute(path).context("파일의 절대 경로를 읽지 못했습니다.")?;
    #[cfg(unix)]
    let bytes = path.as_os_str().as_encoded_bytes();
    #[cfg(not(unix))]
    let bytes = path
        .to_str()
        .context("파일 경로를 UTF-8로 읽을 수 없습니다.")?
        .as_bytes();
    CString::new(bytes).context("파일 경로에 널 문자가 있습니다.")
}

#[repr(C)]
struct Handle {
    _opaque: [u8; 0],
}

#[repr(C)]
struct RenderContext {
    _opaque: [u8; 0],
}

#[repr(C)]
struct RenderParam {
    kind: c_int,
    data: *mut c_void,
}

impl RenderParam {
    fn new<T>(kind: c_int, data: *const T) -> Self {
        Self {
            kind,
            data: data.cast_mut().cast(),
        }
    }

    fn end() -> Self {
        Self {
            kind: 0,
            data: ptr::null_mut(),
        }
    }
}

const RENDER_API_TYPE: c_int = 1;
const RENDER_BLOCK_FOR_TARGET_TIME: c_int = 12;
const RENDER_SW_SIZE: c_int = 17;
const RENDER_SW_FORMAT: c_int = 18;
const RENDER_SW_STRIDE: c_int = 19;
const RENDER_SW_POINTER: c_int = 20;
const RENDER_UPDATE_FRAME: u64 = 1;

const FORMAT_NONE: c_int = 0;
const FORMAT_STRING: c_int = 1;
const FORMAT_FLAG: c_int = 3;
const FORMAT_DOUBLE: c_int = 5;
const EVENT_NONE: c_int = 0;
const EVENT_SHUTDOWN: c_int = 1;
const EVENT_SET_PROPERTY_REPLY: c_int = 4;
const EVENT_COMMAND_REPLY: c_int = 5;
const EVENT_END_FILE: c_int = 7;
const EVENT_FILE_LOADED: c_int = 8;
const EVENT_PLAYBACK_RESTART: c_int = 21;
const EVENT_PROPERTY_CHANGE: c_int = 22;
const EVENT_QUEUE_OVERFLOW: c_int = 24;
const END_FILE_ERROR: c_int = 4;
const OBSERVE_POSITION: u64 = 1;
const OBSERVE_PAUSE: u64 = 2;
const OBSERVE_EOF: u64 = 3;
const OBSERVE_DECODER: u64 = 4;

fn decoder_label(method: &CStr) -> Decoder {
    let method = method.to_bytes();
    Cow::Borrowed(match method.strip_suffix(b"-copy").unwrap_or(method) {
        b"no" => "CPU",
        b"nvdec" | b"cuda" => "NVDEC",
        b"vaapi" => "VA-API",
        b"d3d11va" => "D3D11VA",
        b"dxva2" => "DXVA2",
        b"videotoolbox" => "VideoToolbox",
        b"vulkan" => "Vulkan Video",
        b"vdpau" => "VDPAU",
        b"qsv" => "Quick Sync",
        b"drm" => "DRM",
        b"mediacodec" => "MediaCodec",
        _ => return Cow::Owned(String::from_utf8_lossy(method).into_owned()),
    })
}

#[repr(u64)]
#[derive(Clone, Copy)]
enum Request {
    Load = 1,
    Subtitle,
    Pause,
    Seek,
    Volume,
    Delay,
}

impl Request {
    fn bit(self) -> u64 {
        1 << self as u64
    }

    fn failure(tag: u64) -> &'static str {
        match tag {
            id if id == Self::Load as u64 => "동영상을 열지 못했습니다.",
            id if id == Self::Subtitle as u64 => "보정 자막을 열지 못했습니다.",
            id if id == Self::Pause as u64 => "재생 상태를 바꾸지 못했습니다.",
            id if id == Self::Seek as u64 => "재생 위치를 이동하지 못했습니다.",
            id if id == Self::Volume as u64 => "볼륨을 바꾸지 못했습니다.",
            id if id == Self::Delay as u64 => "자막 지연을 바꾸지 못했습니다.",
            _ => "미리 보기 명령을 실행하지 못했습니다.",
        }
    }
}

#[repr(C)]
struct Event {
    id: c_int,
    error: c_int,
    userdata: u64,
    data: *const c_void,
}

#[repr(C)]
struct EventProperty {
    name: *const c_char,
    format: c_int,
    data: *const c_void,
}

// Only the stable prefix of mpv_event_end_file is needed.
#[repr(C)]
struct EndFile {
    reason: c_int,
    error: c_int,
}

type Wakeup = Option<unsafe extern "C" fn(*mut c_void)>;

macro_rules! mpv_api {
    ($($name:ident: $signature:ty),+ $(,)?) => {
        struct Api {
            $($name: $signature,)+
            _library: Library,
        }

        impl Api {
            fn from_library(library: Library) -> Result<Self> {
                // Check the ABI before using the fixed event and render parameter IDs.
                unsafe {
                    let version = library
                        .get::<unsafe extern "C" fn() -> c_ulong>(b"mpv_client_api_version\0")
                        .context("libmpv 버전을 확인하지 못했습니다.")?();
                    if version >> 16 != 2 {
                        bail!("libmpv 클라이언트 API 2.x가 필요합니다 (현재 {}.{}).", version >> 16, version & 0xffff);
                    }
                    Ok(Self {
                        $($name: *library.get::<$signature>(concat!(stringify!($name), "\0").as_bytes())
                            .with_context(|| concat!("libmpv 기능이 없습니다: ", stringify!($name)))?,)+
                        _library: library,
                    })
                }
            }
        }
    };
}

mpv_api! {
    mpv_create: unsafe extern "C" fn() -> *mut Handle,
    mpv_initialize: unsafe extern "C" fn(*mut Handle) -> c_int,
    mpv_terminate_destroy: unsafe extern "C" fn(*mut Handle),
    mpv_error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    mpv_set_option_string: unsafe extern "C" fn(*mut Handle, *const c_char, *const c_char) -> c_int,
    mpv_command_async: unsafe extern "C" fn(*mut Handle, u64, *const *const c_char) -> c_int,
    mpv_set_property_async: unsafe extern "C" fn(*mut Handle, u64, *const c_char, c_int, *mut c_void) -> c_int,
    mpv_observe_property: unsafe extern "C" fn(*mut Handle, u64, *const c_char, c_int) -> c_int,
    mpv_wait_event: unsafe extern "C" fn(*mut Handle, f64) -> *const Event,
    mpv_set_wakeup_callback: unsafe extern "C" fn(*mut Handle, Wakeup, *mut c_void),
    mpv_render_context_create: unsafe extern "C" fn(*mut *mut RenderContext, *mut Handle, *mut RenderParam) -> c_int,
    mpv_render_context_set_update_callback: unsafe extern "C" fn(*mut RenderContext, Wakeup, *mut c_void),
    mpv_render_context_update: unsafe extern "C" fn(*mut RenderContext) -> u64,
    mpv_render_context_render: unsafe extern "C" fn(*mut RenderContext, *mut RenderParam) -> c_int,
    mpv_render_context_free: unsafe extern "C" fn(*mut RenderContext),
}

impl Api {
    fn load(path: &str) -> Result<Self> {
        if !path.is_empty() {
            let library = unsafe { Library::new(path) }
                .with_context(|| format!("libmpv를 열지 못했습니다: {path}"))?;
            return Self::from_library(library);
        }
        #[cfg(target_os = "windows")]
        const NAMES: &[&str] = &["libmpv-2.dll", "mpv-2.dll", "libmpv.dll", "mpv.dll"];
        #[cfg(target_os = "macos")]
        const NAMES: &[&str] = &[
            "libmpv.2.dylib",
            "libmpv.dylib",
            "/opt/homebrew/lib/libmpv.2.dylib",
            "/opt/homebrew/lib/libmpv.dylib",
            "/usr/local/lib/libmpv.2.dylib",
            "/usr/local/lib/libmpv.dylib",
            "/opt/local/lib/libmpv.2.dylib",
            "/opt/local/lib/libmpv.dylib",
        ];
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        const NAMES: &[&str] = &["libmpv.so.2", "libmpv.so"];
        let mut incompatible = None;
        for &name in NAMES {
            if let Ok(library) = unsafe { Library::new(name) } {
                match Self::from_library(library) {
                    Ok(api) => return Ok(api),
                    Err(error) => incompatible = Some(error),
                }
            }
        }
        Err(incompatible.unwrap_or_else(|| {
            anyhow!("libmpv를 찾지 못했습니다. libmpv를 설치하거나 라이브러리 경로를 지정하세요.")
        }))
    }

    fn check(&self, code: c_int, action: &str) -> Result<()> {
        if code < 0 {
            let reason = unsafe { CStr::from_ptr((self.mpv_error_string)(code)) };
            bail!("{action} ({})", reason.to_string_lossy());
        }
        Ok(())
    }
}

struct Core {
    api: Api,
    handle: *mut Handle,
    render: *mut RenderContext,
    wake: Arc<SyncSender<()>>,
}

unsafe extern "C" fn wake_worker(context: *mut c_void) {
    // Core keeps the sender alive until both callbacks have been cleared.
    let wake = unsafe { &*context.cast::<SyncSender<()>>() };
    let _ = wake.try_send(());
}

impl Core {
    fn new(
        api: Api,
        audio: usize,
        audio_output: Option<&CStr>,
        wake: Arc<SyncSender<()>>,
    ) -> Result<Self> {
        let handle = unsafe { (api.mpv_create)() };
        if handle.is_null() {
            bail!("libmpv 재생기를 만들지 못했습니다.");
        }
        let mut core = Self {
            api,
            handle,
            render: ptr::null_mut(),
            wake,
        };
        let aid = CString::new(audio.to_string()).unwrap();
        for (option, value) in [
            (c"config", c"no"),
            (c"terminal", c"no"),
            (c"load-scripts", c"no"),
            (c"osc", c"no"),
            (c"vo", c"libmpv"),
            // mpv probes native copy-back decoders in priority order and falls
            // back to software. The software render API needs CPU-accessible frames.
            (c"hwdec", c"auto-copy"),
            (c"sws-fast", c"yes"),
            (c"video-timing-offset", c"0"),
            (c"audio-display", c"no"),
            (c"autoload-files", c"no"),
            (c"aid", aid.as_c_str()),
            (c"sid", c"no"),
            (c"secondary-sid", c"no"),
            (c"osd-level", c"0"),
            (c"pause", c"yes"),
            (c"keep-open", c"yes"),
        ] {
            core.option(option, value)?;
        }
        if let Some(output) = audio_output {
            core.option(c"ao", output)?;
        }
        let api = &core.api;
        api.check(
            unsafe { (api.mpv_initialize)(handle) },
            "libmpv를 초기화하지 못했습니다.",
        )?;
        let mut params = [
            RenderParam::new(RENDER_API_TYPE, c"sw".as_ptr()),
            RenderParam::end(),
        ];
        api.check(
            unsafe {
                (api.mpv_render_context_create)(&mut core.render, handle, params.as_mut_ptr())
            },
            "libmpv 소프트웨어 렌더러를 초기화하지 못했습니다.",
        )?;
        for (tag, name, format) in [
            (OBSERVE_POSITION, c"time-pos", FORMAT_DOUBLE),
            (OBSERVE_PAUSE, c"pause", FORMAT_FLAG),
            (OBSERVE_EOF, c"eof-reached", FORMAT_FLAG),
            (OBSERVE_DECODER, c"hwdec-current", FORMAT_STRING),
        ] {
            api.check(
                unsafe { (api.mpv_observe_property)(handle, tag, name.as_ptr(), format) },
                "재생 상태를 구독하지 못했습니다.",
            )?;
        }
        let context = Arc::as_ptr(&core.wake).cast_mut().cast();
        unsafe {
            (api.mpv_set_wakeup_callback)(handle, Some(wake_worker), context);
            (api.mpv_render_context_set_update_callback)(core.render, Some(wake_worker), context);
        }
        Ok(core)
    }

    fn option(&self, name: &CStr, value: &CStr) -> Result<()> {
        let code =
            unsafe { (self.api.mpv_set_option_string)(self.handle, name.as_ptr(), value.as_ptr()) };
        if code < 0 {
            self.api.check(
                code,
                &format!(
                    "libmpv 설정을 적용하지 못했습니다: {}",
                    name.to_string_lossy()
                ),
            )?;
        }
        Ok(())
    }

    fn command(&self, [command, arg, mode]: [&CStr; 3], request: Request) -> Result<()> {
        let argv = [command.as_ptr(), arg.as_ptr(), mode.as_ptr(), ptr::null()];
        let code =
            unsafe { (self.api.mpv_command_async)(self.handle, request as u64, argv.as_ptr()) };
        self.api.check(code, Request::failure(request as u64))
    }

    fn set<T>(&self, name: &CStr, format: c_int, mut value: T, request: Request) -> Result<()> {
        let code = unsafe {
            (self.api.mpv_set_property_async)(
                self.handle,
                request as u64,
                name.as_ptr(),
                format,
                (&mut value as *mut T).cast(),
            )
        };
        self.api.check(code, Request::failure(request as u64))
    }

    fn control(&self, control: Control) -> Result<Request> {
        let request = match control {
            Control::Play(play, _) => {
                self.set(c"pause", FORMAT_FLAG, c_int::from(!play), Request::Pause)?;
                Request::Pause
            }
            Control::Seek(seconds, _) => {
                let target = CString::new(seconds.to_string()).unwrap();
                self.command([c"seek", &target, c"absolute+exact"], Request::Seek)?;
                Request::Seek
            }
            Control::Volume(percent) => {
                self.set(c"volume", FORMAT_DOUBLE, percent, Request::Volume)?;
                Request::Volume
            }
            Control::Delay(seconds) => {
                self.set(c"sub-delay", FORMAT_DOUBLE, seconds, Request::Delay)?;
                Request::Delay
            }
        };
        Ok(request)
    }

    fn run(
        &self,
        subtitle: &CStr,
        input: &Mailbox,
        updates: Receiver<()>,
        latest: &Mutex<Snapshot>,
    ) -> Result<()> {
        let mut position = 0.0;
        let mut paused = true;
        let mut eof = false;
        let mut ready = false;
        let mut busy = 0_u64;
        let (mut plays, mut seeks) = (0, 0);
        let mut play_sent = None;
        let mut seek_sent = None;
        let mut restarted = false;
        loop {
            if input.lock().unwrap().is_none() {
                return Ok(());
            }

            let mut changed = false;
            let mut decoder = None;
            loop {
                // mpv owns event data until the next call to mpv_wait_event.
                let event = unsafe { &*(self.api.mpv_wait_event)(self.handle, 0.0) };
                match event.id {
                    EVENT_NONE => break,
                    EVENT_SHUTDOWN => bail!("libmpv 재생이 종료되었습니다."),
                    EVENT_QUEUE_OVERFLOW => bail!("libmpv 재생 이벤트가 너무 많이 쌓였습니다."),
                    EVENT_FILE_LOADED => {
                        self.command([c"sub-add", subtitle, c"select"], Request::Subtitle)?;
                    }
                    EVENT_END_FILE => {
                        let end = unsafe { &*event.data.cast::<EndFile>() };
                        if end.reason == END_FILE_ERROR {
                            self.api.check(end.error, "동영상을 재생하지 못했습니다.")?;
                        }
                        eof = true;
                        changed = true;
                    }
                    EVENT_SET_PROPERTY_REPLY | EVENT_COMMAND_REPLY => {
                        busy &= !(1 << event.userdata);
                        self.api
                            .check(event.error, Request::failure(event.userdata))?;
                        if event.userdata == Request::Pause as u64
                            && let Some((play, id)) = play_sent.take()
                        {
                            paused = !play;
                            plays = id;
                            changed = true;
                        }
                        if event.id == EVENT_COMMAND_REPLY
                            && event.userdata == Request::Subtitle as u64
                        {
                            ready = true;
                            changed = true;
                        }
                    }
                    EVENT_PLAYBACK_RESTART => restarted = true,
                    EVENT_PROPERTY_CHANGE => {
                        let property = unsafe { &*event.data.cast::<EventProperty>() };
                        match (event.userdata, property.format) {
                            (OBSERVE_POSITION, FORMAT_DOUBLE) => {
                                position = unsafe { *property.data.cast::<f64>() };
                                changed = true;
                            }
                            (OBSERVE_PAUSE, FORMAT_FLAG) => {
                                paused = unsafe { *property.data.cast::<c_int>() } != 0;
                                changed = true;
                            }
                            (OBSERVE_EOF, FORMAT_FLAG) => {
                                eof = unsafe { *property.data.cast::<c_int>() } != 0;
                                changed = true;
                            }
                            (OBSERVE_DECODER, FORMAT_STRING) => {
                                let method = unsafe {
                                    CStr::from_ptr(*property.data.cast::<*const c_char>())
                                };
                                decoder = Some(decoder_label(method));
                            }
                            (OBSERVE_DECODER, FORMAT_NONE) => {
                                decoder = Some(Cow::Borrowed(DECODER_PENDING));
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }

            // A seek is done once mpv has accepted it and shows the new position.
            if restarted
                && busy & Request::Seek.bit() == 0
                && let Some((target, id)) = seek_sent.take()
            {
                position = target;
                seeks = id;
                changed = true;
            }

            if ready {
                let pending = {
                    let mut input = input.lock().unwrap();
                    let Some(controls) = input.as_mut() else {
                        return Ok(());
                    };
                    controls.take_ready(busy)
                };
                for control in pending {
                    match control {
                        Control::Play(play, id) => play_sent = Some((play, id)),
                        Control::Seek(target, id) => {
                            seek_sent = Some((target, id));
                            restarted = false;
                        }
                        Control::Volume(_) | Control::Delay(_) => {}
                    }
                    busy |= self.control(control)?.bit();
                }
            }

            let frame = if ready
                && unsafe { (self.api.mpv_render_context_update)(self.render) }
                    & RENDER_UPDATE_FRAME
                    != 0
            {
                // An unread frame would be replaced anyway. Reuse its allocation.
                let pixels = latest
                    .lock()
                    .unwrap()
                    .frame
                    .take()
                    .map_or_else(Vec::new, |(pixels, _, _)| pixels);
                Some(self.frame(pixels)?)
            } else {
                None
            };
            if changed || decoder.is_some() || frame.is_some() {
                let mut state = latest.lock().unwrap();
                state.position = position;
                state.playing = ready && !paused && !eof;
                state.ended = eof;
                state.plays = plays;
                state.seeks = seeks;
                if decoder.is_some() {
                    state.decoder = decoder;
                }
                if let Some(frame) = frame {
                    state.frame = Some(frame);
                }
            }
            if updates.recv().is_err() {
                return Ok(());
            }
        }
    }

    fn frame(&self, mut pixels: Vec<u8>) -> Result<Frame> {
        pixels.resize(PIXEL_BYTES + RENDER_ALIGNMENT - 1, 0);
        let base = pixels.as_mut_ptr();
        let offset = base.align_offset(RENDER_ALIGNMENT);
        let data = unsafe { base.add(offset) };
        let size = [WIDTH as c_int, HEIGHT as c_int];
        let timing: c_int = 0;
        let stride = STRIDE;
        // mpv fits the source display aspect into this surface and adds black bars.
        let mut params = [
            RenderParam::new(RENDER_SW_SIZE, size.as_ptr()),
            RenderParam::new(RENDER_SW_FORMAT, c"bgr0".as_ptr()),
            RenderParam::new(RENDER_SW_STRIDE, &stride),
            RenderParam::new(RENDER_SW_POINTER, data),
            RenderParam::new(RENDER_BLOCK_FOR_TARGET_TIME, &timing),
            RenderParam::end(),
        ];
        self.api.check(
            unsafe { (self.api.mpv_render_context_render)(self.render, params.as_mut_ptr()) },
            "미리 보기 프레임을 그리지 못했습니다.",
        )?;
        if offset == 0 {
            for alpha in pixels[3..PIXEL_BYTES].iter_mut().step_by(4) {
                *alpha = 255;
            }
        } else {
            // Shift the aligned output and make it opaque in one pass. Both ranges
            // are initialized; each read is aligned and precedes its overlapping write.
            let src = data.cast::<u32>();
            let dst = base.cast::<u32>();
            let opaque = u32::from_ne_bytes([0, 0, 0, 255]);
            for i in 0..PIXEL_BYTES / 4 {
                unsafe { dst.add(i).write_unaligned(src.add(i).read() | opaque) };
            }
        }
        pixels.truncate(PIXEL_BYTES);
        Ok((pixels, WIDTH, HEIGHT))
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        unsafe {
            (self.api.mpv_set_wakeup_callback)(self.handle, None, ptr::null_mut());
            if !self.render.is_null() {
                (self.api.mpv_render_context_set_update_callback)(
                    self.render,
                    None,
                    ptr::null_mut(),
                );
                (self.api.mpv_render_context_free)(self.render);
            }
            (self.api.mpv_terminate_destroy)(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;
    use std::time::{Duration, Instant};

    #[test]
    fn busy_seek_keeps_only_the_latest_target_without_blocking_volume() {
        let mut controls = Controls::default();
        for target in 0..10_000_u32 {
            controls.set(Control::Seek(f64::from(target), target.into()));
        }
        controls.set(Control::Volume(45.0));
        let mut ready = controls.take_ready(Request::Seek.bit());
        assert!(matches!(ready.next(), Some(Control::Volume(45.0))));
        assert!(ready.next().is_none());
        let mut ready = controls.take_ready(0);
        assert!(matches!(ready.next(), Some(Control::Seek(9999.0, 9999))));
        assert!(ready.next().is_none());
    }

    #[test]
    fn explicit_missing_library_reports_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing-libmpv");
        let error = Api::load(path.to_str().unwrap()).err().unwrap();
        assert!(error.to_string().contains("missing-libmpv"));
    }

    #[test]
    #[ignore = "requires ffmpeg with libx264 and libmpv"]
    fn preview_observes_active_decoder() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let subtitle = [Cue {
            start: 2000,
            end: 3000,
            text: "Preview".into(),
        }];
        let library = std::env::var("MPV_TEST_LIBRARY").unwrap_or_default();
        keep_loaded(&library)?;
        let h264_decoder = std::env::var("MPV_TEST_DECODER").ok();

        for (codec, pixel_format, expected) in [
            ("libx264", "yuv420p", h264_decoder.as_deref()),
            ("qtrle", "rgb24", Some("CPU")),
        ] {
            let video = dir.path().join(format!("{codec}.mov"));
            let status = Command::new("ffmpeg")
                .args([
                    "-nostdin",
                    "-loglevel",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=c=blue:s=320x240:r=24:d=1",
                    "-c:v",
                    codec,
                    "-pix_fmt",
                    pixel_format,
                ])
                .arg(&video)
                .status()?;
            assert!(status.success());

            let mut player = Player::open(&video, &subtitle, 0, &library, Some(c"null"))?;
            assert_eq!(player.decoder(), DECODER_PENDING);
            frame_at(&mut player, 0.0, false)?;
            let deadline = Instant::now() + Duration::from_secs(3);
            while player.decoder() == DECODER_PENDING {
                assert!(
                    Instant::now() < deadline,
                    "decoder was not reported for {codec}"
                );
                thread::sleep(Duration::from_millis(10));
                player.tick()?;
            }
            assert!(!player.decoder().is_empty());
            if let Some(expected) = expected {
                assert_eq!(player.decoder(), expected, "{codec}");
            }
            eprintln!("Active preview decoder for {codec}: {}", player.decoder());
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires ffmpeg, libmpv with software rendering, and a system font"]
    fn software_preview_fits_video_and_delays_only_the_external_subtitle() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let internal = dir.path().join("internal.srt");
        let external = [Cue {
            start: 250,
            end: 1250,
            text: "EXTERNAL SUBTITLE".into(),
        }];
        let video = dir.path().join("video.mkv");
        fs::write(
            &internal,
            "1\n00:00:00,000 --> 00:00:03,000\nINTERNAL SUBTITLE\n\n",
        )?;
        let status = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=320x240:r=24:d=3",
            ])
            .args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=mono:d=3", "-i"])
            .arg(&internal)
            .args([
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map",
                "1:a",
                "-map",
                "2:s",
                "-c:v",
                "ffv1",
                "-c:a",
                "pcm_s16le",
                "-c:s",
                "srt",
            ])
            .arg(&video)
            .status()?;
        assert!(status.success());

        let library = std::env::var("MPV_TEST_LIBRARY").unwrap_or_default();
        keep_loaded(&library)?;
        let mut player = Player::open(&video, &external, 1, &library, Some(c"null"))?;
        let frame = frame_at(&mut player, 0.0, false)?;
        let (pixels, width, height) = frame;
        assert_eq!((width, height), (800, 450));
        assert_eq!(&pixels[..4], &[0, 0, 0, 255]);
        assert!(pixels[3..].iter().step_by(4).all(|&alpha| alpha == 255));
        assert!(!player.playing());

        // A requested position counts at once, so quick relative seeks add up.
        for _ in 0..7 {
            player.tick()?;
            player.seek(player.position() + 0.1);
        }
        frame_at(&mut player, 0.7, true)?;
        player.delay(1.4);
        frame_at(&mut player, 0.7, false)?;
        player.seek(2.0);
        frame_at(&mut player, 2.0, true)?;
        player.volume(25.0);
        player.play(true);
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            player.tick()?;
            if player.playing() && player.position() > 2.1 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "playback did not advance from the paused seek"
            );
            thread::sleep(Duration::from_millis(10));
        }
        while !player.ended() {
            player.tick()?;
            assert!(Instant::now() < deadline, "the end was not reported");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!player.playing());
        player.seek(0.0);
        assert!(!player.ended());
        Ok(())
    }

    /// Closing the last player unloads libmpv while its threads may still run,
    /// which can crash the tests.
    fn keep_loaded(library: &str) -> Result<()> {
        std::mem::forget(Api::load(library)?);
        Ok(())
    }

    fn frame_at(player: &mut Player, position: f64, subtitle: bool) -> Result<Frame> {
        // Hardware decoder initialization can exceed four seconds on a busy GPU.
        // Subsequent seeks still use the normal frame deadline.
        let timeout = if player.decoder() == DECODER_PENDING {
            15
        } else {
            4
        };
        let deadline = Instant::now() + Duration::from_secs(timeout);
        while Instant::now() < deadline {
            if let Some(frame) = player.tick()? {
                let pixels = &frame.0;
                let center = &pixels[STRIDE * 125 + WIDTH as usize * 2..][..4];
                let has_subtitle = pixels[STRIDE * 300..]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|pixel| pixel[0] > 200 && pixel[1] > 200 && pixel[2] > 200);
                if (player.position() - position).abs() < 0.12
                    && center[0] > 220
                    && center[1] < 40
                    && center[2] < 40
                    && has_subtitle == subtitle
                {
                    return Ok(frame);
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        bail!("expected video frame at {position}s (subtitle visible: {subtitle})")
    }
}
