use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use libloading::Library;
use std::ffi::{CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
struct Status {
    duration: f64,
    position: f64,
    paused: bool,
    ended: bool,
    error: Option<String>,
    #[cfg(feature = "qa")]
    volume: f64,
}

enum Command {
    Pause(bool),
    Seek(f64),
    Volume(u8),
}

#[derive(Default)]
struct Latest {
    status: Status,
    frame: Option<ColorImage>,
}

pub struct Player {
    tx: Sender<Command>,
    worker: std::thread::JoinHandle<()>,
    shared: Arc<Mutex<Latest>>,
    pub texture: Option<TextureHandle>,
    status: Status,
    seek: Option<f64>,
    volume: u8,
}

pub struct Soundtrack {
    playing: bool,
    input: Sender<Command>,
    status: Arc<Mutex<Status>>,
}

impl Soundtrack {
    pub fn open(path: PathBuf, volume: u8, repaint: &Context) -> Self {
        let (input, commands) = mpsc::channel();
        let status = Arc::new(Mutex::new(Status::default()));
        let output = Arc::clone(&status);
        let ctx = repaint.clone();
        std::thread::spawn(move || {
            if let Err(error) = play_soundtrack(&path, volume, commands, &output, &ctx) {
                output.lock().unwrap().error = Some(error);
                ctx.request_repaint();
            }
        });
        Self {
            playing: false,
            input,
            status,
        }
    }

    pub fn set_playing(&mut self, playing: bool) {
        if self.playing != playing {
            self.playing = playing;
            let _ = self.input.send(Command::Pause(!playing));
        }
    }

    pub fn error(&self) -> Option<String> {
        self.status.lock().unwrap().error.clone()
    }

    #[cfg(feature = "qa")]
    pub fn position(&self) -> f64 {
        self.status.lock().unwrap().position
    }
}

impl Player {
    #[cfg(feature = "qa")]
    pub fn reported_volume(&self) -> f64 {
        self.status.volume
    }

    pub fn open(path: PathBuf, audio: bool, volume: u8, repaint: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Mutex::new(Latest::default()));
        let output = Arc::clone(&shared);
        let ctx = repaint.clone();
        let worker = std::thread::spawn(move || {
            if let Err(error) = run(&path, audio, volume, rx, &output, &ctx) {
                let mut state = output.lock().unwrap();
                state.status.error = Some(error);
                ctx.request_repaint();
            }
        });
        Self {
            tx,
            worker,
            shared,
            texture: None,
            status: Status::default(),
            seek: None,
            volume,
        }
    }

    #[cfg(windows)]
    pub fn stop(self) -> std::thread::JoinHandle<()> {
        self.worker
    }

    pub fn update(&mut self, ctx: &Context) {
        let (frame, latest) = {
            let mut state = self.shared.lock().unwrap();
            (state.frame.take(), state.status.clone())
        };
        self.status = latest;
        if let Some(frame) = frame {
            if let Some(texture) = &mut self.texture {
                texture.set(frame, TextureOptions::LINEAR);
            } else {
                self.texture = Some(ctx.load_texture("video-frame", frame, TextureOptions::LINEAR));
            }
        }
    }

    pub fn done(&self) -> bool {
        self.status.ended || self.status.error.is_some()
    }

    pub fn message(&self) -> &str {
        self.status.error.as_deref().unwrap_or("動画を読み込み中…")
    }

    #[cfg(feature = "qa")]
    pub fn duration(&self) -> f64 {
        self.status.duration
    }

    #[cfg(feature = "qa")]
    pub fn position(&self) -> f64 {
        self.status.position
    }

    pub fn set_playing(&self, playing: bool) {
        let _ = self.tx.send(Command::Pause(!playing));
    }

    pub fn toggle(&self) {
        if self.status.ended {
            let _ = self.tx.send(Command::Seek(0.0));
            self.set_playing(true);
        } else {
            self.set_playing(self.status.paused);
        }
    }

    pub fn controls(&mut self, ui: &mut eframe::egui::Ui, audio: bool) -> Option<u8> {
        ui.horizontal_wrapped(|ui| {
            let label = if self.status.paused || self.status.ended {
                "再生"
            } else {
                "一時停止"
            };
            if ui.button(label).clicked() {
                self.toggle();
            }
            if self.status.duration > 0.0 {
                let mut position = self.seek.unwrap_or(self.status.position);
                let slider = ui.add(
                    eframe::egui::Slider::new(&mut position, 0.0..=self.status.duration)
                        .show_value(false)
                        .clamping(eframe::egui::SliderClamping::Always),
                );
                if slider.dragged() {
                    self.seek = Some(position);
                } else if slider.drag_stopped() || slider.changed() {
                    self.seek = None;
                    let _ = self.tx.send(Command::Seek(position));
                }
                ui.label(format!(
                    "{} / {}",
                    timestamp(position),
                    timestamp(self.status.duration)
                ));
            }
            if !audio {
                return None;
            }
            let volume = ui.add(eframe::egui::Slider::new(&mut self.volume, 0..=100).text("音量"));
            #[cfg(feature = "qa")]
            if crate::qa::video_volume().is_some() {
                ui.ctx()
                    .data_mut(|data| data.insert_temp(crate::qa::video_volume_slider(), volume.id));
            }
            if volume.changed() {
                let _ = self.tx.send(Command::Volume(self.volume));
                return Some(self.volume);
            }
            None
        })
        .inner
    }
}

fn timestamp(value: f64) -> String {
    let seconds = value.max(0.0) as u64;
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

type Handle = *mut c_void;

#[repr(C)]
struct Param {
    kind: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct Event {
    id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

struct Api {
    _library: Library,
    create: unsafe extern "C" fn() -> Handle,
    option: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    initialize: unsafe extern "C" fn(Handle) -> c_int,
    destroy: unsafe extern "C" fn(Handle),
    command: unsafe extern "C" fn(Handle, u64, *const *const c_char) -> c_int,
    wait: unsafe extern "C" fn(Handle, f64) -> *const Event,
    property: unsafe extern "C" fn(Handle, *const c_char, c_int, *mut c_void) -> c_int,
    render_create: unsafe extern "C" fn(*mut Handle, Handle, *mut Param) -> c_int,
    render_update: unsafe extern "C" fn(Handle) -> u64,
    render: unsafe extern "C" fn(Handle, *mut Param) -> c_int,
    render_free: unsafe extern "C" fn(Handle),
}

impl Api {
    fn load() -> Result<Self, String> {
        let path = std::env::current_exe()
            .map_err(|error| error.to_string())?
            .with_file_name(if cfg!(windows) {
                "libmpv-2.dll"
            } else {
                "libmpv.so.2"
            });
        #[cfg(test)]
        let path = std::env::var_os("XYVIEW_TEST_VIDEO_DLL")
            .map(PathBuf::from)
            .unwrap_or(path);
        // Only the explicit runtime next to the application is loaded.
        let library = unsafe { Library::new(&path) }
            .map_err(|error| format!("動画ランタイムを開けません ({error})"))?;
        macro_rules! symbol {
            ($name:literal) => {
                *unsafe { library.get(concat!($name, "\0").as_bytes()) }
                    .map_err(|error| error.to_string())?
            };
        }
        Ok(Self {
            create: symbol!("mpv_create"),
            option: symbol!("mpv_set_option_string"),
            initialize: symbol!("mpv_initialize"),
            destroy: symbol!("mpv_terminate_destroy"),
            command: symbol!("mpv_command_async"),
            wait: symbol!("mpv_wait_event"),
            property: symbol!("mpv_get_property"),
            render_create: symbol!("mpv_render_context_create"),
            render_update: symbol!("mpv_render_context_update"),
            render: symbol!("mpv_render_context_render"),
            render_free: symbol!("mpv_render_context_free"),
            _library: library,
        })
    }
}

struct Session<'a> {
    api: &'a Api,
    handle: Handle,
    renderer: Handle,
    pixels: Vec<u32>,
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        // The rendering context must be destroyed before its owning mpv handle.
        unsafe {
            if !self.renderer.is_null() {
                (self.api.render_free)(self.renderer);
            }
            (self.api.destroy)(self.handle);
        }
    }
}

impl<'a> Session<'a> {
    fn new(api: &'a Api, audio: bool, render: bool) -> Result<Self, String> {
        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            return Err("動画の再生を初期化できません".to_owned());
        }
        let mut session = Self {
            api,
            handle,
            renderer: null_mut(),
            pixels: Vec::new(),
        };
        // The backend and render calls share this worker thread.
        unsafe {
            for (key, value) in [
                (c"config", c"no"),
                (c"load-scripts", c"no"),
                (c"terminal", c"no"),
                (c"vo", if render { c"libmpv" } else { c"null" }),
                (c"ytdl", c"no"),
                (c"input-default-bindings", c"no"),
                (c"sub-auto", c"no"),
                (c"audio-file-auto", c"no"),
                (c"keep-open", c"yes"),
                (c"idle", c"yes"),
                (c"hwdec", c"no"),
                (c"mute", if audio { c"no" } else { c"yes" }),
                (c"force-window", c"no"),
                (
                    c"audio-display",
                    if render { c"embedded-first" } else { c"no" },
                ),
                (c"vid", if render { c"auto" } else { c"no" }),
                (c"pause", if render { c"no" } else { c"yes" }),
            ] {
                let _ = (api.option)(handle, key.as_ptr(), value.as_ptr());
            }
            if (api.initialize)(handle) < 0 {
                return Err("動画エンジンを初期化できません".to_owned());
            }
            if !render {
                return Ok(session);
            }
            let mut params = [
                Param {
                    kind: 1,
                    data: c"sw".as_ptr().cast_mut().cast(),
                },
                Param {
                    kind: 0,
                    data: null_mut(),
                },
            ];
            if (api.render_create)(&mut session.renderer, handle, params.as_mut_ptr()) < 0 {
                return Err("動画の描画を初期化できません".to_owned());
            }
        }
        Ok(session)
    }

    fn command(&self, arguments: &[&str]) -> Result<(), String> {
        let args: Vec<CString> = arguments
            .iter()
            .map(|argument| CString::new(*argument))
            .collect::<Result<_, _>>()
            .map_err(|error| error.to_string())?;
        let pointers: Vec<_> = args
            .iter()
            .map(|argument| argument.as_ptr())
            .chain(Some(null()))
            .collect();
        let status = unsafe { (self.api.command)(self.handle, 0, pointers.as_ptr()) };
        if status < 0 {
            Err(format!("動画操作に失敗しました ({status})"))
        } else {
            Ok(())
        }
    }

    fn property<T: Default>(&self, key: &std::ffi::CStr, format: c_int) -> T {
        let mut value = T::default();
        unsafe {
            (self.api.property)(
                self.handle,
                key.as_ptr(),
                format,
                (&mut value as *mut T).cast(),
            );
        }
        value
    }

    fn render_frame(&mut self, edge: usize) -> Option<ColorImage> {
        let width = usize::try_from(self.property::<i64>(c"dwidth", 4)).ok()?;
        let height = usize::try_from(self.property::<i64>(c"dheight", 4)).ok()?;
        if width == 0 || height == 0 {
            return None;
        }
        let scale = (edge as f64 / width.max(height) as f64).min(1.0);
        let (width, height) = (
            (width as f64 * scale).round().max(1.0) as usize,
            (height as f64 * scale).round().max(1.0) as usize,
        );
        let row = width.next_multiple_of(16);
        self.pixels.resize(row * height, 0);
        let mut size = [width as c_int, height as c_int];
        let mut stride = row * std::mem::size_of::<u32>();
        let mut block = 0 as c_int;
        let mut params = [
            Param {
                kind: 17,
                data: size.as_mut_ptr().cast(),
            },
            Param {
                kind: 18,
                data: c"rgb0".as_ptr().cast_mut().cast(),
            },
            Param {
                kind: 19,
                data: (&mut stride as *mut usize).cast(),
            },
            Param {
                kind: 20,
                data: self.pixels.as_mut_ptr().cast(),
            },
            Param {
                kind: 12,
                data: (&mut block as *mut c_int).cast(),
            },
            Param {
                kind: 0,
                data: null_mut(),
            },
        ];
        if unsafe { (self.api.render)(self.renderer, params.as_mut_ptr()) } < 0 {
            return None;
        }
        let mut colors = Vec::with_capacity(width * height);
        for line in self.pixels.chunks_exact(row) {
            colors.extend(line[..width].iter().map(|pixel| {
                let [r, g, b, _] = pixel.to_ne_bytes();
                eframe::egui::Color32::from_rgb(r, g, b)
            }));
        }
        Some(ColorImage::new([width, height], colors))
    }
}

fn play_soundtrack(
    path: &Path,
    volume: u8,
    input: Receiver<Command>,
    output: &Mutex<Status>,
    repaint: &Context,
) -> Result<(), String> {
    if !path.is_file() {
        return Err("指定したBGMファイルが見つかりません".into());
    }
    let api = Api::load()?;
    let session = Session::new(&api, true, false)?;
    #[cfg(feature = "qa")]
    if crate::qa::soundtrack() {
        session.command(&["set", "ao", "null"])?;
    }
    session.command(&["set", "volume", &volume.to_string()])?;
    session.command(&["set", "loop-file", "inf"])?;
    session.command(&["loadfile", &path.to_string_lossy(), "replace"])?;
    loop {
        match input.recv_timeout(Duration::from_millis(60)) {
            Ok(Command::Pause(paused)) => {
                session.command(&["set", "pause", if paused { "yes" } else { "no" }])?
            }
            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
        loop {
            let Some(event) = (unsafe { (api.wait)(session.handle, 0.0).as_ref() }) else {
                break;
            };
            match event.id {
                0 => break,
                1 => return Ok(()),
                7 => return Err("この音声ファイルを再生できませんでした".into()),
                _ => {}
            }
        }
        let position = session.property::<f64>(c"time-pos", 5);
        let mut status = output.lock().unwrap();
        let first_audio = status.position == 0.0 && position > 0.0;
        status.position = position;
        if first_audio {
            repaint.request_repaint();
        }
    }
}

fn run(
    path: &Path,
    audio: bool,
    volume: u8,
    input: Receiver<Command>,
    output: &Mutex<Latest>,
    repaint: &Context,
) -> Result<(), String> {
    let api = Api::load()?;
    let mut session = Session::new(&api, audio, true)?;
    #[cfg(feature = "qa")]
    if crate::qa::video_volume().is_some() {
        session.command(&["set", "ao", "null"])?;
    }
    if audio {
        session.command(&["set", "volume", &volume.to_string()])?;
    }
    session.command(&["loadfile", &path.to_string_lossy(), "replace"])?;
    let mut last_properties = Instant::now();
    let mut repaint_pending = false;
    loop {
        match input.recv_timeout(Duration::from_millis(12)) {
            Ok(Command::Pause(paused)) => {
                session.command(&["set", "pause", if paused { "yes" } else { "no" }])?
            }
            Ok(Command::Seek(position)) => {
                session.command(&["seek", &format!("{position:.3}"), "absolute"])?
            }
            Ok(Command::Volume(volume)) => {
                session.command(&["set", "volume", &volume.to_string()])?
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        // Read event fields before the next wait, which invalidates the event pointer.
        loop {
            let Some(event) = (unsafe { (api.wait)(session.handle, 0.0).as_ref() }) else {
                break;
            };
            match event.id {
                0 => break,
                1 => return Ok(()),
                7 => {
                    // The end-file payload starts with the reason and its playback error.
                    if let Some(ending) = unsafe { event.data.cast::<[c_int; 2]>().as_ref() } {
                        if ending[0] == 4 {
                            return Err(format!("動画を開けません ({})", ending[1]));
                        }
                    }
                }
                _ => {}
            }
        }
        let frame_requested = unsafe { (api.render_update)(session.renderer) } & 1 != 0;
        let frame = frame_requested.then(|| session.render_frame(960)).flatten();
        if last_properties.elapsed() >= Duration::from_millis(100) {
            let status = Status {
                duration: session.property(c"duration", 5),
                position: session.property(c"time-pos", 5),
                paused: session.property::<c_int>(c"pause", 3) != 0,
                ended: session.property::<c_int>(c"eof-reached", 3) != 0,
                error: None,
                #[cfg(feature = "qa")]
                volume: session.property(c"volume", 5),
            };
            let mut state = output.lock().unwrap();
            repaint_pending |= status.paused != state.status.paused
                || status.ended != state.status.ended
                || status.duration != state.status.duration
                || status.position != state.status.position;
            state.status = status;
            last_properties = Instant::now();
        }
        if let Some(frame) = frame {
            output.lock().unwrap().frame = Some(frame);
            repaint_pending = true;
        }
        if repaint_pending {
            repaint.request_repaint();
            repaint_pending = false;
        }
    }
    Ok(())
}

pub(crate) fn thumbnail(
    path: &Path,
    edge: usize,
    wanted: &dyn Fn() -> bool,
) -> Option<image::RgbaImage> {
    if !wanted() {
        return None;
    }
    let api = Api::load().ok()?;
    let mut session = Session::new(&api, false, true).ok()?;
    session.command(&["set", "aid", "no"]).ok()?;
    session
        .command(&["loadfile", &path.to_string_lossy(), "replace"])
        .ok()?;
    let deadline = Instant::now() + Duration::from_millis(1350);
    while Instant::now() < deadline && wanted() {
        // Drain status events as well as video frames so a broken file returns promptly.
        let event = unsafe { (api.wait)(session.handle, 0.012).as_ref() }?;
        if event.id == 1 || event.id == 7 {
            return None;
        }
        if unsafe { (api.render_update)(session.renderer) } & 1 != 0 {
            if let Some(frame) = session.render_frame(edge) {
                return into_rgba(frame);
            }
        }
    }
    None
}

fn into_rgba(frame: ColorImage) -> Option<image::RgbaImage> {
    let rgba = frame
        .pixels
        .into_iter()
        .flat_map(|color| color.to_array())
        .collect();
    image::RgbaImage::from_raw(frame.size[0] as u32, frame.size[1] as u32, rgba)
}

#[cfg(windows)]
pub fn extract_frames(
    source: &Path,
    times: &[f64],
    edge: u32,
    mut output: impl FnMut(usize, image::RgbaImage) -> Result<(), String>,
) -> Result<(), String> {
    let api = Api::load()?;
    let mut session = Session::new(&api, false, true)?;
    session.command(&["set", "pause", "yes"])?;
    session.command(&["set", "aid", "no"])?;
    session.command(&["loadfile", &source.to_string_lossy(), "replace"])?;
    session.wait_for_frame(false)?;
    let duration = session.property::<f64>(c"duration", 5);
    for (index, &time) in times.iter().enumerate() {
        if !time.is_finite() || time < 0.0 || (duration > 0.0 && time >= duration) {
            return Err(format!(
                "{time:.3}秒は動画の範囲外です（長さ {duration:.3} 秒）"
            ));
        }
        if index > 0 || time != 0.0 {
            session.command(&["seek", &format!("{time:.3}"), "absolute+exact"])?;
            session.wait_for_frame(true)?;
        }
        let frame = session
            .render_frame(edge.clamp(1, 6000) as usize)
            .and_then(into_rgba)
            .ok_or_else(|| format!("{time:.3}秒の画像を取得できません"))?;
        output(index, frame)?;
    }
    Ok(())
}

#[cfg(windows)]
impl Session<'_> {
    fn wait_for_frame(&self, seeking: bool) -> Result<(), String> {
        const SHUTDOWN: c_int = 1;
        const COMMAND_REPLY: c_int = 5;
        const END_FILE: c_int = 7;
        const SEEK: c_int = 20;
        const PLAYBACK_RESTART: c_int = 21;
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut restarting = !seeking;
        let mut restarted = false;
        let mut frame_pending = false;
        while Instant::now() < deadline {
            let Some(event) = (unsafe { (self.api.wait)(self.handle, 0.015).as_ref() }) else {
                break;
            };
            match event.id {
                SHUTDOWN | END_FILE => {
                    return Err("フレームを取得する前に動画が終了しました".into());
                }
                COMMAND_REPLY if event.error < 0 => {
                    return Err(format!("動画を操作できません ({})", event.error));
                }
                SEEK => {
                    restarting = true;
                    frame_pending = false;
                }
                PLAYBACK_RESTART if restarting => restarted = true,
                _ => {}
            }
            frame_pending |= unsafe { (self.api.render_update)(self.renderer) } & 1 != 0;
            if restarted && frame_pending {
                return Ok(());
            }
        }
        Err("動画のフレームを取得するまでの待ち時間を超えました".into())
    }
}
