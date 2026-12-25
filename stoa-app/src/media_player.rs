//! Lightweight inline audio and video player backed by dynamically loaded
//! `libmpv.so.2`.
//!
//! No extra Cargo crates or link-time coupling are required. `libmpv` is opened
//! lazily on first playback, runs all calls on a single dedicated OS thread,
//! and renders video frames directly into BGRA buffers compatible with GPUI's
//! [`gpui::RenderImage`].

use std::ffi::{CStr, CString, c_char, c_double, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};

pub const VIDEO_PREVIEW_WIDTH: u32 = 480;
pub const VIDEO_PREVIEW_HEIGHT: u32 = 270;

const MPV_FORMAT_FLAG: c_int = 3;
const MPV_FORMAT_DOUBLE: c_int = 5;

const MPV_RENDER_PARAM_INVALID: c_int = 0;
const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;

const MPV_RENDER_UPDATE_FRAME: u64 = 1;

const MPV_EVENT_SHUTDOWN: c_int = 1;
const MPV_EVENT_END_FILE: c_int = 7;

#[repr(C)]
struct MpvEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct MpvRenderParam {
    param_type: c_int,
    data: *mut c_void,
}

enum MpvHandle {}
enum MpvRenderContext {}

struct MpvLib {
    _dl: *mut c_void,
    create: unsafe extern "C" fn() -> *mut MpvHandle,
    initialize: unsafe extern "C" fn(*mut MpvHandle) -> c_int,
    terminate_destroy: unsafe extern "C" fn(*mut MpvHandle),
    set_option_string: unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int,
    command: unsafe extern "C" fn(*mut MpvHandle, *const *const c_char) -> c_int,
    set_property: unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int,
    get_property: unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int,
    wait_event: unsafe extern "C" fn(*mut MpvHandle, c_double) -> *mut MpvEvent,
    render_context_create:
        unsafe extern "C" fn(*mut *mut MpvRenderContext, *mut MpvHandle, *mut MpvRenderParam) -> c_int,
    render_context_update: unsafe extern "C" fn(*mut MpvRenderContext) -> u64,
    render_context_render:
        unsafe extern "C" fn(*mut MpvRenderContext, *mut MpvRenderParam) -> c_int,
    render_context_free: unsafe extern "C" fn(*mut MpvRenderContext),
}

// SAFETY: `MpvLib` holds only resolved function pointers and an immutable
// `dlopen` handle kept alive for the lifetime of the process.
unsafe impl Send for MpvLib {}
unsafe impl Sync for MpvLib {}

static MPV_LIB: OnceLock<Result<MpvLib, String>> = OnceLock::new();

unsafe fn load_sym<T: Copy>(handle: *mut c_void, name: &[u8]) -> Result<T, String> {
    let ptr = unsafe { libc::dlsym(handle, name.as_ptr().cast()) };
    if ptr.is_null() {
        let label = CStr::from_bytes_with_nul(name)
            .ok()
            .and_then(|s| s.to_str().ok())
            .unwrap_or("unknown");
        return Err(format!("missing libmpv symbol: {label}"));
    }
    Ok(unsafe { std::mem::transmute_copy(&ptr) })
}

fn load_mpv() -> Result<&'static MpvLib, String> {
    MPV_LIB
        .get_or_init(|| {
            let candidates: [&[u8]; 2] = [b"libmpv.so.2\0", b"libmpv.so\0"];
            let mut handle = std::ptr::null_mut();
            for name in candidates {
                handle = unsafe { libc::dlopen(name.as_ptr().cast(), libc::RTLD_LAZY | libc::RTLD_LOCAL) };
                if !handle.is_null() {
                    break;
                }
            }
            if handle.is_null() {
                return Err("libmpv.so.2 is not installed".to_owned());
            }
            // SAFETY: all signatures match /usr/include/mpv/{client,render}.h.
            unsafe {
                Ok(MpvLib {
                    _dl: handle,
                    create: load_sym(handle, b"mpv_create\0")?,
                    initialize: load_sym(handle, b"mpv_initialize\0")?,
                    terminate_destroy: load_sym(handle, b"mpv_terminate_destroy\0")?,
                    set_option_string: load_sym(handle, b"mpv_set_option_string\0")?,
                    command: load_sym(handle, b"mpv_command\0")?,
                    set_property: load_sym(handle, b"mpv_set_property\0")?,
                    get_property: load_sym(handle, b"mpv_get_property\0")?,
                    wait_event: load_sym(handle, b"mpv_wait_event\0")?,
                    render_context_create: load_sym(handle, b"mpv_render_context_create\0")?,
                    render_context_update: load_sym(handle, b"mpv_render_context_update\0")?,
                    render_context_render: load_sym(handle, b"mpv_render_context_render\0")?,
                    render_context_free: load_sym(handle, b"mpv_render_context_free\0")?,
                })
            }
        })
        .as_ref()
        .map_err(Clone::clone)
}

pub fn format_timestamp(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "0:00".to_owned();
    }
    let total = seconds.floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[derive(Clone, Debug, Default)]
pub struct PlayerSnapshot {
    pub playing: bool,
    pub position: f64,
    pub duration: f64,
    pub muted: bool,
    pub ended: bool,
    pub error: Option<String>,
    pub frame_seq: u64,
}

impl PlayerSnapshot {
    pub fn progress_fraction(&self) -> f32 {
        if self.duration <= 0.0 || !self.duration.is_finite() {
            return 0.0;
        }
        (self.position / self.duration).clamp(0.0, 1.0) as f32
    }
}

struct SharedState {
    snapshot: PlayerSnapshot,
    frame: Option<(u32, u32, Vec<u8>)>,
}

enum PlayerCmd {
    TogglePause,
    SeekAbsolute(f64),
    SeekRelative(f64),
    ToggleMute,
    Stop,
}

pub struct MediaPlayer {
    is_video: bool,
    tx: Sender<PlayerCmd>,
    shared: Arc<Mutex<SharedState>>,
    thread: Option<JoinHandle<()>>,
}

impl MediaPlayer {
    pub fn start(path: PathBuf, is_video: bool, start_paused: bool) -> Result<Self, String> {
        let lib = load_mpv()?;
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Mutex::new(SharedState {
            snapshot: PlayerSnapshot {
                playing: !start_paused,
                ..PlayerSnapshot::default()
            },
            frame: None,
        }));
        let shared_worker = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("stoa-mpv-preview".into())
            .spawn(move || run_player(lib, path, is_video, start_paused, rx, shared_worker))
            .map_err(|e| format!("failed to start media player thread: {e}"))?;
        Ok(Self {
            is_video,
            tx,
            shared,
            thread: Some(thread),
        })
    }

    pub fn is_video(&self) -> bool {
        self.is_video
    }

    pub fn toggle_pause(&self) {
        let _ = self.tx.send(PlayerCmd::TogglePause);
    }

    pub fn seek_absolute(&self, seconds: f64) {
        if seconds.is_finite() {
            let _ = self.tx.send(PlayerCmd::SeekAbsolute(seconds.max(0.0)));
        }
    }

    pub fn seek_relative(&self, delta: f64) {
        if delta.is_finite() {
            let _ = self.tx.send(PlayerCmd::SeekRelative(delta));
        }
    }

    pub fn toggle_mute(&self) {
        let _ = self.tx.send(PlayerCmd::ToggleMute);
    }

    pub fn poll(&self) -> (PlayerSnapshot, Option<(u32, u32, Vec<u8>)>) {
        let mut guard = self
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (guard.snapshot.clone(), guard.frame.take())
    }
}

impl Drop for MediaPlayer {
    fn drop(&mut self) {
        let _ = self.tx.send(PlayerCmd::Stop);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

unsafe fn set_opt(lib: &MpvLib, ctx: *mut MpvHandle, key: &[u8], val: &[u8]) {
    let _ = unsafe { (lib.set_option_string)(ctx, key.as_ptr().cast(), val.as_ptr().cast()) };
}

unsafe fn get_double(lib: &MpvLib, ctx: *mut MpvHandle, key: &[u8]) -> Option<f64> {
    let mut out: c_double = 0.0;
    let rc = unsafe {
        (lib.get_property)(
            ctx,
            key.as_ptr().cast(),
            MPV_FORMAT_DOUBLE,
            (&mut out as *mut c_double).cast(),
        )
    };
    (rc >= 0 && out.is_finite()).then_some(out)
}

unsafe fn get_flag(lib: &MpvLib, ctx: *mut MpvHandle, key: &[u8]) -> Option<bool> {
    let mut out: c_int = 0;
    let rc = unsafe {
        (lib.get_property)(
            ctx,
            key.as_ptr().cast(),
            MPV_FORMAT_FLAG,
            (&mut out as *mut c_int).cast(),
        )
    };
    (rc >= 0).then_some(out != 0)
}

unsafe fn set_flag(lib: &MpvLib, ctx: *mut MpvHandle, key: &[u8], val: bool) {
    let mut flag: c_int = c_int::from(val);
    let _ = unsafe {
        (lib.set_property)(
            ctx,
            key.as_ptr().cast(),
            MPV_FORMAT_FLAG,
            (&mut flag as *mut c_int).cast(),
        )
    };
}

unsafe fn send_cmd(lib: &MpvLib, ctx: *mut MpvHandle, args: &[*const c_char]) {
    let _ = unsafe { (lib.command)(ctx, args.as_ptr()) };
}

struct MpvGuard<'a> {
    lib: &'a MpvLib,
    ctx: *mut MpvHandle,
    render: *mut MpvRenderContext,
}

impl Drop for MpvGuard<'_> {
    fn drop(&mut self) {
        // libmpv requires freeing the render context strictly before destroying core.
        unsafe {
            if !self.render.is_null() {
                (self.lib.render_context_free)(self.render);
                self.render = std::ptr::null_mut();
            }
            if !self.ctx.is_null() {
                (self.lib.terminate_destroy)(self.ctx);
                self.ctx = std::ptr::null_mut();
            }
        }
    }
}

fn set_error(shared: &Mutex<SharedState>, msg: String) {
    let mut guard = shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.snapshot.playing = false;
    guard.snapshot.error = Some(msg);
}

fn run_player(
    lib: &'static MpvLib,
    path: PathBuf,
    is_video: bool,
    start_paused: bool,
    rx: Receiver<PlayerCmd>,
    shared: Arc<Mutex<SharedState>>,
) {
    let c_path = match CString::new(path.as_os_str().as_bytes()) {
        Ok(c) => c,
        Err(_) => {
            set_error(&shared, "Invalid file path".to_owned());
            return;
        }
    };

    let ctx = unsafe { (lib.create)() };
    if ctx.is_null() {
        set_error(&shared, "Failed to create libmpv instance".to_owned());
        return;
    }
    let mut guard = MpvGuard {
        lib,
        ctx,
        render: std::ptr::null_mut(),
    };

    unsafe {
        set_opt(lib, ctx, b"terminal\0", b"no\0");
        set_opt(lib, ctx, b"msg-level\0", b"all=no\0");
        set_opt(lib, ctx, b"keep-open\0", b"yes\0");
        set_opt(lib, ctx, b"sub\0", b"no\0");
        set_opt(lib, ctx, b"audio-display\0", b"no\0");
        if start_paused {
            set_opt(lib, ctx, b"pause\0", b"yes\0");
        }
        if is_video {
            set_opt(lib, ctx, b"vo\0", b"libmpv\0");
            set_opt(lib, ctx, b"hwdec\0", b"auto-safe\0");
        } else {
            set_opt(lib, ctx, b"vid\0", b"no\0");
            set_opt(lib, ctx, b"vo\0", b"null\0");
        }
        if (lib.initialize)(ctx) < 0 {
            set_error(&shared, "Failed to initialize libmpv".to_owned());
            return;
        }

        if is_video {
            let mut render_ctx: *mut MpvRenderContext = std::ptr::null_mut();
            let mut params = [
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_API_TYPE,
                    data: b"sw\0".as_ptr() as *mut c_void,
                },
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_INVALID,
                    data: std::ptr::null_mut(),
                },
            ];
            if (lib.render_context_create)(&mut render_ctx, ctx, params.as_mut_ptr()) < 0
                || render_ctx.is_null()
            {
                set_error(&shared, "Failed to initialize libmpv video renderer".to_owned());
                return;
            }
            guard.render = render_ctx;
        }

        let load_cmd = [
            b"loadfile\0".as_ptr().cast(),
            c_path.as_ptr(),
            std::ptr::null(),
        ];
        send_cmd(lib, ctx, &load_cmd);
    }

    let stride = (VIDEO_PREVIEW_WIDTH as usize) * 4;
    let mut render_buf = if is_video {
        vec![0u8; stride * (VIDEO_PREVIEW_HEIGHT as usize)]
    } else {
        Vec::new()
    };
    let mut frame_seq = 0u64;
    let mut ended = false;

    loop {
        let mut stop = false;
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                PlayerCmd::Stop => {
                    stop = true;
                    break;
                }
                PlayerCmd::TogglePause => unsafe {
                    let paused = get_flag(lib, ctx, b"pause\0").unwrap_or(false);
                    if ended && paused {
                        let restart = [
                            b"seek\0".as_ptr().cast(),
                            b"0\0".as_ptr().cast(),
                            b"absolute\0".as_ptr().cast(),
                            std::ptr::null(),
                        ];
                        send_cmd(lib, ctx, &restart);
                        ended = false;
                    }
                    set_flag(lib, ctx, b"pause\0", !paused);
                },
                PlayerCmd::SeekAbsolute(secs) => {
                    if let Ok(c_secs) = CString::new(format!("{secs:.3}")) {
                        unsafe {
                            let cmd = [
                                b"seek\0".as_ptr().cast(),
                                c_secs.as_ptr(),
                                b"absolute\0".as_ptr().cast(),
                                std::ptr::null(),
                            ];
                            send_cmd(lib, ctx, &cmd);
                        }
                        ended = false;
                    }
                }
                PlayerCmd::SeekRelative(delta) => {
                    if let Ok(c_delta) = CString::new(format!("{delta:.3}")) {
                        unsafe {
                            let cmd = [
                                b"seek\0".as_ptr().cast(),
                                c_delta.as_ptr(),
                                b"relative\0".as_ptr().cast(),
                                std::ptr::null(),
                            ];
                            send_cmd(lib, ctx, &cmd);
                        }
                        ended = false;
                    }
                }
                PlayerCmd::ToggleMute => unsafe {
                    let muted = get_flag(lib, ctx, b"mute\0").unwrap_or(false);
                    set_flag(lib, ctx, b"mute\0", !muted);
                },
            }
        }
        if stop {
            break;
        }

        let mut wait_secs = if is_video { 0.016 } else { 0.05 };
        loop {
            let ev = unsafe { (lib.wait_event)(ctx, wait_secs) };
            wait_secs = 0.0;
            if ev.is_null() {
                break;
            }
            let event_id = unsafe { (*ev).event_id };
            if event_id == 0 {
                break;
            }
            if event_id == MPV_EVENT_SHUTDOWN {
                stop = true;
                break;
            }
            if event_id == MPV_EVENT_END_FILE {
                ended = true;
            }
        }
        if stop {
            break;
        }

        let new_frame = if is_video && !guard.render.is_null() {
            let flags = unsafe { (lib.render_context_update)(guard.render) };
            if flags & MPV_RENDER_UPDATE_FRAME != 0 {
                let mut sw_size: [c_int; 2] = [
                    VIDEO_PREVIEW_WIDTH as c_int,
                    VIDEO_PREVIEW_HEIGHT as c_int,
                ];
                let mut sw_stride = stride;
                let mut params = [
                    MpvRenderParam {
                        param_type: MPV_RENDER_PARAM_SW_SIZE,
                        data: sw_size.as_mut_ptr().cast(),
                    },
                    MpvRenderParam {
                        param_type: MPV_RENDER_PARAM_SW_FORMAT,
                        data: b"bgra\0".as_ptr() as *mut c_void,
                    },
                    MpvRenderParam {
                        param_type: MPV_RENDER_PARAM_SW_STRIDE,
                        data: (&mut sw_stride as *mut usize).cast(),
                    },
                    MpvRenderParam {
                        param_type: MPV_RENDER_PARAM_SW_POINTER,
                        data: render_buf.as_mut_ptr().cast(),
                    },
                    MpvRenderParam {
                        param_type: MPV_RENDER_PARAM_INVALID,
                        data: std::ptr::null_mut(),
                    },
                ];
                let rc = unsafe { (lib.render_context_render)(guard.render, params.as_mut_ptr()) };
                if rc >= 0 {
                    frame_seq = frame_seq.wrapping_add(1);
                    Some((
                        VIDEO_PREVIEW_WIDTH,
                        VIDEO_PREVIEW_HEIGHT,
                        render_buf.clone(),
                    ))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        let position = unsafe { get_double(lib, ctx, b"time-pos\0") }.unwrap_or(0.0);
        let duration = unsafe { get_double(lib, ctx, b"duration\0") }.unwrap_or(0.0);
        let paused = unsafe { get_flag(lib, ctx, b"pause\0") }.unwrap_or(false);
        let muted = unsafe { get_flag(lib, ctx, b"mute\0") }.unwrap_or(false);
        let eof = unsafe { get_flag(lib, ctx, b"eof-reached\0") }.unwrap_or(false);
        if eof {
            ended = true;
        }

        let mut state = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.snapshot.playing = !paused && !eof;
        state.snapshot.position = position;
        state.snapshot.duration = duration;
        state.snapshot.muted = muted;
        state.snapshot.ended = ended;
        state.snapshot.frame_seq = frame_seq;
        if let Some(frame) = new_frame {
            state.frame = Some(frame);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::format_timestamp;

    #[test]
    fn formats_timestamps_cleanly() {
        assert_eq!(format_timestamp(0.0), "0:00");
        assert_eq!(format_timestamp(65.9), "1:05");
        assert_eq!(format_timestamp(3661.0), "1:01:01");
        assert_eq!(format_timestamp(-5.0), "0:00");
    }
}
