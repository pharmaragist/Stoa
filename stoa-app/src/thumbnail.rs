use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;

use gpui::{Context, EventEmitter, Resource, SharedString};
use md5::{Digest, Md5};

const CACHE_TIER: &str = "large";
const THUMB_SIZE: u32 = 256;
const FAIL_APP_DIR: &str = "stoa";
const MAX_CONCURRENT_JOBS: usize = 4;
const MAX_QUEUED_JOBS: usize = 256;
const GENERATOR_TIMEOUT: Duration = Duration::from_secs(20);
const STALE_TEMP_AGE: Duration = Duration::from_secs(60 * 60);
const FAILURE_TAG: &str = "Stoa::Persistent";
pub const MAX_THUMBNAIL_STATUSES: usize = 1024;

const HEX: &[u8; 16] = b"0123456789abcdef";
const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const PNG_IEND: &[u8; 12] = b"\x00\x00\x00\x00IEND\xae\x42\x60\x82";

pub fn supports_mime(mime: &str) -> bool {
    mime == "inode/directory"
        || mime.starts_with("image/")
        || mime.starts_with("video/")
        || mime.starts_with("audio/")
        || mime == "application/pdf"
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ThumbnailKey {
    hash: SharedString,
}

impl ThumbnailKey {
    pub fn new(path: &Path) -> Self {
        let digest = Md5::digest(file_uri(path).as_bytes());
        let mut hash = String::with_capacity(32);
        for byte in digest {
            hash.push(HEX[(byte >> 4) as usize] as char);
            hash.push(HEX[(byte & 0x0f) as usize] as char);
        }
        Self {
            hash: SharedString::from(hash),
        }
    }

    pub fn cache_name(&self) -> &str {
        &self.hash
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ThumbnailInfo {
    pub key: ThumbnailKey,
    pub source: Arc<Path>,
    pub mime: SharedString,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ThumbnailStatus {
    Ready(Arc<Path>),
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThumbnailEvent {
    Ready,
    Failed,
}

fn cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("thumbnails")
}

pub struct ThumbnailCache {
    tier_dir: PathBuf,
    fail_dir: PathBuf,
    statuses: HashMap<ThumbnailKey, ThumbnailStatus>,
    order: VecDeque<ThumbnailKey>,
    pending: HashSet<ThumbnailKey>,
    queue: VecDeque<ThumbnailWork>,
    active_jobs: usize,
}

impl ThumbnailCache {
    pub fn new() -> Self {
        let base = cache_dir();
        let tier_dir = base.join(CACHE_TIER);
        let fail_dir = base.join("fail").join(FAIL_APP_DIR);
        let _ = fs::create_dir_all(&tier_dir);
        let _ = fs::create_dir_all(&fail_dir);
        cleanup_stale_temps(&tier_dir, SystemTime::now(), STALE_TEMP_AGE);
        Self {
            tier_dir,
            fail_dir,
            statuses: HashMap::new(),
            order: VecDeque::new(),
            pending: HashSet::new(),
            queue: VecDeque::new(),
            active_jobs: 0,
        }
    }

    pub fn status(&self, key: &ThumbnailKey) -> Option<&ThumbnailStatus> {
        self.statuses.get(key)
    }

    pub fn resource(&self, key: &ThumbnailKey) -> Option<Resource> {
        match self.statuses.get(key) {
            Some(ThumbnailStatus::Ready(path)) => Some(Resource::Path(path.clone())),
            _ => None,
        }
    }

    /// Whether a thumbnail is already queued, running or resolved.
    pub fn contains(&self, key: &ThumbnailKey) -> bool {
        self.pending.contains(key) || self.statuses.contains_key(key)
    }

    pub fn len(&self) -> usize {
        self.statuses.len()
    }

    pub fn is_empty(&self) -> bool {
        self.statuses.is_empty()
    }

    pub fn clear_queue(&mut self) {
        while let Some(dropped) = self.queue.pop_back() {
            self.pending.remove(&dropped.key);
        }
    }

    pub fn request(
        &mut self,
        key: &ThumbnailKey,
        source: &Path,
        mtime: i64,
        mime: &str,
        cx: &mut Context<Self>,
    ) {
        if self.pending.contains(key) || self.statuses.contains_key(key) {
            return;
        }
        self.pending.insert(key.clone());
        // Newest visible folder work is prioritized by clearing the queue on
        // directory changes; requests within a folder stay in render order.
        self.queue.push_back(ThumbnailWork {
            tier_dir: self.tier_dir.clone(),
            fail_dir: self.fail_dir.clone(),
            key: key.clone(),
            source: source.to_path_buf(),
            mtime,
            mime: mime.to_owned(),
        });
        while self.queue.len() > MAX_QUEUED_JOBS {
            let Some(dropped) = self.queue.pop_back() else {
                break;
            };
            self.pending.remove(&dropped.key);
        }
        self.pump(cx);
    }

    fn pump(&mut self, cx: &mut Context<Self>) {
        while self.active_jobs < MAX_CONCURRENT_JOBS {
            let Some(work) = self.queue.pop_front() else {
                break;
            };
            self.active_jobs += 1;
            let key = work.key.clone();
            let this = cx.entity().downgrade();
            cx.spawn(async move |_, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move { produce(work) })
                    .await;
                let event = match result {
                    ThumbnailStatus::Ready(_) => ThumbnailEvent::Ready,
                    ThumbnailStatus::Failed => ThumbnailEvent::Failed,
                };
                let _ = this.update(cx, |this, cx| {
                    this.active_jobs = this.active_jobs.saturating_sub(1);
                    this.pending.remove(&key);
                    this.statuses.insert(key.clone(), result);
                    this.order.push_back(key);
                    while this.order.len() > MAX_THUMBNAIL_STATUSES {
                        let Some(oldest) = this.order.pop_front() else {
                            break;
                        };
                        this.statuses.remove(&oldest);
                    }
                    cx.emit(event);
                    cx.notify();
                    this.pump(cx);
                });
            })
            .detach();
        }
    }
}

impl Default for ThumbnailCache {
    fn default() -> Self {
        Self::new()
    }
}

impl EventEmitter<ThumbnailEvent> for ThumbnailCache {}

struct ThumbnailWork {
    tier_dir: PathBuf,
    fail_dir: PathBuf,
    key: ThumbnailKey,
    source: PathBuf,
    mtime: i64,
    mime: String,
}

struct ProduceError {
    error: io::Error,
    persistent: bool,
}

impl ProduceError {
    fn persistent(error: io::Error) -> Self {
        Self {
            error,
            persistent: true,
        }
    }

    fn transient(error: io::Error) -> Self {
        Self {
            error,
            persistent: false,
        }
    }
}

fn produce(work: ThumbnailWork) -> ThumbnailStatus {
    let uri = file_uri(&work.source);
    match try_produce(&work, &uri) {
        Ok(path) => ThumbnailStatus::Ready(path.into()),
        Err(failure) => {
            tracing::debug!("thumbnail unavailable for {:?}: {}", work.source, failure.error);
            if failure.persistent {
                mark_failed(&work.fail_dir, &work.key, &uri, work.mtime);
            }
            ThumbnailStatus::Failed
        }
    }
}

fn try_produce(work: &ThumbnailWork, uri: &str) -> Result<PathBuf, ProduceError> {
    let filename = format!("{}.png", work.key.cache_name());
    let cached = work.tier_dir.join(&filename);
    if has_valid_metadata(&cached, uri, work.mtime) {
        return Ok(cached);
    }

    let fail = work.fail_dir.join(&filename);
    if has_valid_failure_marker(&fail, uri, work.mtime) {
        return Err(ProduceError::persistent(io::Error::new(
            io::ErrorKind::NotFound,
            "XDG failure marker exists",
        )));
    }

    let mut temp = tempfile::Builder::new()
        .prefix(".stoa-thumb-")
        .suffix(".png")
        .tempfile_in(&work.tier_dir)
        .map_err(ProduceError::transient)?;

    generate(&work.source, &work.mime, temp.path(), THUMB_SIZE)?;
    let bytes = fs::read(temp.path()).map_err(ProduceError::transient)?;
    let tagged = inject_xdg_text_chunks(&bytes, uri, work.mtime, Some(&work.mime), false)
        .map_err(ProduceError::transient)?;

    temp.as_file_mut()
        .set_len(0)
        .map_err(ProduceError::transient)?;
    io::Seek::seek(temp.as_file_mut(), io::SeekFrom::Start(0)).map_err(ProduceError::transient)?;
    temp.write_all(&tagged).map_err(ProduceError::transient)?;
    temp.persist(&cached)
        .map_err(|error| ProduceError::transient(error.error))?;
    Ok(cached)
}

fn cleanup_stale_temps(dir: &Path, now: SystemTime, max_age: Duration) {
    let Ok(read) = fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with(".stoa-thumb-") {
            continue;
        }
        let stale = entry
            .metadata()
            .ok()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > max_age);
        if stale {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn has_valid_metadata(path: &Path, uri: &str, mtime: i64) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let Ok(reader) = png::Decoder::new(BufReader::new(file)).read_info() else {
        return false;
    };
    let mut uri_ok = false;
    let mut mtime_ok = false;
    for chunk in &reader.info().uncompressed_latin1_text {
        match chunk.keyword.as_str() {
            "Thumb::URI" => uri_ok = chunk.text == uri,
            "Thumb::MTime" => mtime_ok = chunk.text.parse::<i64>().ok() == Some(mtime),
            _ => {}
        }
    }
    uri_ok && mtime_ok
}

fn has_valid_failure_marker(path: &Path, uri: &str, mtime: i64) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let Ok(reader) = png::Decoder::new(BufReader::new(file)).read_info() else {
        return false;
    };
    let mut uri_ok = false;
    let mut mtime_ok = false;
    let mut persistent = false;
    for chunk in &reader.info().uncompressed_latin1_text {
        match chunk.keyword.as_str() {
            "Thumb::URI" => uri_ok = chunk.text == uri,
            "Thumb::MTime" => mtime_ok = chunk.text.parse::<i64>().ok() == Some(mtime),
            FAILURE_TAG => persistent = chunk.text == "1",
            _ => {}
        }
    }
    uri_ok && mtime_ok && persistent
}

fn inject_xdg_text_chunks(
    png_bytes: &[u8],
    uri: &str,
    mtime: i64,
    mime: Option<&str>,
    persistent_failure: bool,
) -> io::Result<Vec<u8>> {
    if !png_bytes.starts_with(PNG_SIG) || !png_bytes.ends_with(PNG_IEND) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid PNG structure",
        ));
    }

    let mtime_str = mtime.to_string();
    let mut out = Vec::with_capacity(png_bytes.len() + 256);
    out.extend_from_slice(&png_bytes[..png_bytes.len() - PNG_IEND.len()]);
    write_text_chunk(&mut out, b"Thumb::URI", uri.as_bytes());
    write_text_chunk(&mut out, b"Thumb::MTime", mtime_str.as_bytes());
    if let Some(mime) = mime {
        write_text_chunk(&mut out, b"Thumb::Mimetype", mime.as_bytes());
    }
    if persistent_failure {
        write_text_chunk(&mut out, FAILURE_TAG.as_bytes(), b"1");
    }
    out.extend_from_slice(PNG_IEND);
    Ok(out)
}

fn write_text_chunk(out: &mut Vec<u8>, keyword: &[u8], value: &[u8]) {
    let data_len = (keyword.len() + 1 + value.len()) as u32;
    out.extend_from_slice(&data_len.to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(b"tEXt");
    out.extend_from_slice(keyword);
    out.push(0);
    out.extend_from_slice(value);
    let crc = crc32(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn mark_failed(fail_dir: &Path, key: &ThumbnailKey, uri: &str, mtime: i64) {
    let mut minimal_png = Vec::new();
    let mut encoder = png::Encoder::new(&mut minimal_png, 1, 1);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    let Ok(mut writer) = encoder.write_header() else {
        return;
    };
    if writer.write_image_data(&[0]).is_err() || writer.finish().is_err() {
        return;
    }
    let Ok(tagged) = inject_xdg_text_chunks(&minimal_png, uri, mtime, None, true) else {
        return;
    };
    let dest = fail_dir.join(format!("{}.png", key.cache_name()));
    if let Ok(mut temp) = tempfile::NamedTempFile::new_in(fail_dir)
        && temp.write_all(&tagged).is_ok()
    {
        let _ = temp.persist(dest);
    }
}

fn generate(source: &Path, mime: &str, output: &Path, size: u32) -> Result<(), ProduceError> {
    if mime == "inode/directory" {
        let preview = folder_preview(source).ok_or_else(|| {
            ProduceError::persistent(io::Error::new(
                io::ErrorKind::NotFound,
                "folder contains no previewable image",
            ))
        })?;
        return generate_image(&preview, output, size).or_else(|_| ffmpeg_frame(&preview, output, size, false, false));
    }
    if mime.starts_with("image/") {
        return generate_image(source, output, size).or_else(|_| ffmpeg_frame(source, output, size, false, false));
    }
    if mime.starts_with("video/") {
        return ffmpeg_frame(source, output, size, true, false);
    }
    if mime.starts_with("audio/") {
        return ffmpeg_frame(source, output, size, false, true);
    }
    if mime == "application/pdf" {
        return pdf_first_page(source, output, size);
    }
    Err(ProduceError::persistent(io::Error::new(
        io::ErrorKind::Unsupported,
        "no local thumbnail generator for this mime type",
    )))
}

fn generate_image(source: &Path, output: &Path, size: u32) -> Result<(), ProduceError> {
    let image = image::ImageReader::open(source)
        .map_err(ProduceError::transient)?
        .with_guessed_format()
        .map_err(ProduceError::transient)?
        .decode()
        .map_err(|error| match error {
            image::ImageError::Unsupported(_) => ProduceError::persistent(io::Error::new(
                io::ErrorKind::Unsupported,
                error.to_string(),
            )),
            _ => ProduceError::transient(io::Error::new(io::ErrorKind::InvalidData, error.to_string())),
        })?;
    let thumb = image.thumbnail(size, size);
    thumb
        .save_with_format(output, image::ImageFormat::Png)
        .map_err(|error| ProduceError::transient(io::Error::new(io::ErrorKind::Other, error.to_string())))
}

/// Representative image for a folder's preview emblem: the name-sorted first
/// image directly inside the folder, the same simple rule Dolphin-style
/// previews use. The scan is bounded and runs on the thumbnail worker, never
/// the UI.
fn folder_preview(directory: &Path) -> Option<PathBuf> {
    const MAX_SCAN: usize = 128;
    let mut candidates: Vec<PathBuf> = fs::read_dir(directory)
        .ok()?
        .take(MAX_SCAN)
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            !path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with('.'))
                && path.is_file()
        })
        .collect();
    candidates.sort();
    candidates
        .into_iter()
        .find(|path| crate::display::mime_from_name(path).is_some_and(|m| m.starts_with("image/")))
}

fn ffmpeg_frame(
    source: &Path,
    output: &Path,
    size: u32,
    seek_video: bool,
    cover_only: bool,
) -> Result<(), ProduceError> {
    let scale = format!("scale={size}:{size}:force_original_aspect_ratio=decrease");
    let mut command = Command::new("ffmpeg");
    command
        .arg("-hide_banner")
        .arg("-loglevel")
        .arg("error")
        .arg("-nostdin")
        .arg("-y")
        .arg("-filter_threads")
        .arg("1")
        .arg("-threads")
        .arg("1");
    if seek_video {
        command.arg("-ss").arg("00:00:01");
    }
    command
        .arg("-i")
        .arg(source)
        .arg("-an")
        .arg("-sn")
        .arg("-dn")
        .arg("-frames:v")
        .arg("1")
        .arg("-vf")
        .arg(scale);
    if cover_only {
        command.arg("-map").arg("0:v:0");
    }
    command.arg(output);
    run(&mut command)
}

fn pdf_first_page(source: &Path, output: &Path, size: u32) -> Result<(), ProduceError> {
    let stem = output.with_extension("");
    let mut command = Command::new("pdftoppm");
    command
        .arg("-png")
        .arg("-f")
        .arg("1")
        .arg("-l")
        .arg("1")
        .arg("-singlefile")
        .arg("-scale-to")
        .arg(size.to_string())
        .arg(source)
        .arg(stem);
    run(&mut command)
}

fn run(command: &mut Command) -> Result<(), ProduceError> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(ProduceError::transient)?;
    let started = Instant::now();
    let status = loop {
        match child.try_wait().map_err(ProduceError::transient)? {
            Some(status) => break status,
            None if started.elapsed() >= GENERATOR_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ProduceError::transient(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "thumbnail generator timed out",
                )));
            }
            None => thread::sleep(Duration::from_millis(25)),
        }
    };
    if status.success() {
        Ok(())
    } else {
        Err(ProduceError::transient(io::Error::new(
            io::ErrorKind::Other,
            "thumbnail generator failed",
        )))
    }
}

fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in encoded_bytes(path.as_os_str()) {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                uri.push(byte as char)
            }
            _ => {
                uri.push('%');
                uri.push(HEX[(byte >> 4) as usize] as char);
                uri.push(HEX[(byte & 0x0f) as usize] as char);
            }
        }
    }
    uri
}

#[cfg(unix)]
fn encoded_bytes(value: &OsStr) -> &[u8] {
    value.as_bytes()
}

#[cfg(not(unix))]
fn encoded_bytes(value: &OsStr) -> &[u8] {
    value.to_str().unwrap_or_default().as_bytes()
}
