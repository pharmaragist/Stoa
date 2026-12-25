use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;

use async_channel::{Receiver, Sender};
use gpui::{Context, EventEmitter, Resource, SharedString};
use image::ImageEncoder as _;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use md5::{Digest, Md5};

const CACHE_TIER: &str = "large";
const THUMB_SIZE: u32 = 256;
const FAIL_APP_DIR: &str = "stoa";
const MAX_PROBE_WORKERS: usize = 4;
const MAX_QUEUED_JOBS: usize = 512;
const WORKER_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const NOTIFY_BATCH_WINDOW: Duration = Duration::from_millis(16);
const GENERATOR_TIMEOUT: Duration = Duration::from_secs(20);
const STALE_TEMP_AGE: Duration = Duration::from_secs(60 * 60);
const FAILURE_TAG: &str = "Stoa::Persistent";
pub const MAX_THUMBNAIL_STATUSES: usize = 1024;

const HEX: &[u8; 16] = b"0123456789abcdef";
const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const PNG_IHDR_END: usize = 8 + 4 + 4 + 13 + 4;
const MAX_TEXT_CHUNK_LEN: usize = 64 * 1024;

const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

fn max_image_workers() -> usize {
    let cpus = thread::available_parallelism().map_or(4, |n| n.get());
    (cpus / 2).clamp(2, 6)
}

fn max_subprocess_workers() -> usize {
    let cpus = thread::available_parallelism().map_or(4, |n| n.get());
    (cpus / 3).clamp(2, 4)
}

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

#[derive(Clone, Debug)]
pub struct ThumbnailRequest {
    pub key: ThumbnailKey,
    pub source: Arc<Path>,
    pub mtime: i64,
    pub mime: SharedString,
}

pub struct ThumbnailCache {
    tier_dir: PathBuf,
    fail_dir: PathBuf,
    statuses: HashMap<ThumbnailKey, ThumbnailStatus>,
    order: VecDeque<ThumbnailKey>,
    pending: HashSet<ThumbnailKey>,
    generation: u64,
    pool: Arc<ThumbnailPool>,
    results_rx: Receiver<PoolResult>,
    receiver_started: bool,
}

impl ThumbnailCache {
    pub fn new() -> Self {
        let base = cache_dir();
        let tier_dir = base.join(CACHE_TIER);
        let fail_dir = base.join("fail").join(FAIL_APP_DIR);
        let (results_tx, results_rx) = async_channel::unbounded();
        Self {
            pool: Arc::new(ThumbnailPool::new(
                tier_dir.clone(),
                fail_dir.clone(),
                results_tx,
            )),
            tier_dir,
            fail_dir,
            statuses: HashMap::new(),
            order: VecDeque::new(),
            pending: HashSet::new(),
            generation: 0,
            results_rx,
            receiver_started: false,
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
        self.generation = self.generation.wrapping_add(1);
        self.pending.clear();
        self.pool.clear(self.generation);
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
        self.ensure_receiver(cx);
        self.pending.insert(key.clone());
        self.pool.enqueue(vec![PoolJob {
            generation: self.generation,
            work: ThumbnailWork {
                tier_dir: self.tier_dir.clone(),
                fail_dir: self.fail_dir.clone(),
                key: key.clone(),
                source: source.to_path_buf(),
                mtime,
                mime: mime.to_owned(),
            },
        }]);
    }

    /// Submit multiple visible thumbnail requests in one entity update.
    pub fn request_batch(&mut self, requests: Vec<ThumbnailRequest>, cx: &mut Context<Self>) {
        if requests.is_empty() {
            return;
        }
        let mut jobs = Vec::with_capacity(requests.len());
        for req in requests {
            if self.pending.contains(&req.key) || self.statuses.contains_key(&req.key) {
                continue;
            }
            self.pending.insert(req.key.clone());
            jobs.push(PoolJob {
                generation: self.generation,
                work: ThumbnailWork {
                    tier_dir: self.tier_dir.clone(),
                    fail_dir: self.fail_dir.clone(),
                    key: req.key,
                    source: req.source.to_path_buf(),
                    mtime: req.mtime,
                    mime: req.mime.to_string(),
                },
            });
        }
        if jobs.is_empty() {
            return;
        }
        self.ensure_receiver(cx);
        self.pool.enqueue(jobs);
    }

    fn ensure_receiver(&mut self, cx: &mut Context<Self>) {
        if self.receiver_started {
            return;
        }
        self.receiver_started = true;
        let rx = self.results_rx.clone();
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let mut batch = Vec::new();
            while let Ok(first) = rx.recv().await {
                batch.push(first);
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                }
                let still_pending = this
                    .read_with(cx, |this, _| this.pending.len() > batch.len())
                    .unwrap_or(false);
                if still_pending && batch.len() < 16 {
                    cx.background_executor().timer(NOTIFY_BATCH_WINDOW).await;
                    while let Ok(more) = rx.try_recv() {
                        batch.push(more);
                    }
                }
                let drained = std::mem::take(&mut batch);
                let updated = this.update(cx, |this, cx| {
                    let mut changed = false;
                    let mut any_ready = false;
                    for outcome in drained {
                        match outcome {
                            PoolResult::Resolved {
                                generation,
                                key,
                                status,
                            } => {
                                if generation != this.generation {
                                    continue;
                                }
                                this.pending.remove(&key);
                                if matches!(status, ThumbnailStatus::Ready(_)) {
                                    any_ready = true;
                                }
                                this.statuses.insert(key.clone(), status);
                                this.order.push_back(key);
                                while this.order.len() > MAX_THUMBNAIL_STATUSES {
                                    let Some(oldest) = this.order.pop_front() else {
                                        break;
                                    };
                                    this.statuses.remove(&oldest);
                                }
                                changed = true;
                            }
                            PoolResult::Dropped { generation, key } => {
                                if generation == this.generation {
                                    this.pending.remove(&key);
                                }
                            }
                        }
                    }
                    if changed {
                        cx.emit(if any_ready {
                            ThumbnailEvent::Ready
                        } else {
                            ThumbnailEvent::Failed
                        });
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }
}

impl Drop for ThumbnailCache {
    fn drop(&mut self) {
        self.pool.shutdown();
    }
}

impl Default for ThumbnailCache {
    fn default() -> Self {
        Self::new()
    }
}

impl EventEmitter<ThumbnailEvent> for ThumbnailCache {}

enum PoolResult {
    Resolved {
        generation: u64,
        key: ThumbnailKey,
        status: ThumbnailStatus,
    },
    Dropped {
        generation: u64,
        key: ThumbnailKey,
    },
}

struct PoolJob {
    generation: u64,
    work: ThumbnailWork,
}

#[derive(Clone, Copy)]
enum Lane {
    Probe,
    Image,
    Subprocess,
}

struct LaneQueue {
    jobs: VecDeque<PoolJob>,
    live_workers: usize,
    limit: usize,
}

impl LaneQueue {
    fn new(limit: usize) -> Self {
        Self {
            jobs: VecDeque::new(),
            live_workers: 0,
            limit,
        }
    }
}

struct PoolQueues {
    shutdown: bool,
    probe: LaneQueue,
    image: LaneQueue,
    subprocess: LaneQueue,
}

impl PoolQueues {
    fn lane_mut(&mut self, lane: Lane) -> &mut LaneQueue {
        match lane {
            Lane::Probe => &mut self.probe,
            Lane::Image => &mut self.image,
            Lane::Subprocess => &mut self.subprocess,
        }
    }
}

struct ThumbnailPool {
    tier_dir: PathBuf,
    fail_dir: PathBuf,
    init_done: AtomicBool,
    generation: AtomicU64,
    results_tx: Sender<PoolResult>,
    state: Mutex<PoolQueues>,
    wake_probe: Condvar,
    wake_image: Condvar,
    wake_subprocess: Condvar,
}

impl ThumbnailPool {
    fn new(tier_dir: PathBuf, fail_dir: PathBuf, results_tx: Sender<PoolResult>) -> Self {
        Self {
            tier_dir,
            fail_dir,
            init_done: AtomicBool::new(false),
            generation: AtomicU64::new(0),
            results_tx,
            state: Mutex::new(PoolQueues {
                shutdown: false,
                probe: LaneQueue::new(MAX_PROBE_WORKERS),
                image: LaneQueue::new(max_image_workers()),
                subprocess: LaneQueue::new(max_subprocess_workers()),
            }),
            wake_probe: Condvar::new(),
            wake_image: Condvar::new(),
            wake_subprocess: Condvar::new(),
        }
    }

    fn ensure_dirs_once(&self) {
        if self.init_done.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = fs::create_dir_all(&self.tier_dir);
        let _ = fs::create_dir_all(&self.fail_dir);
        cleanup_stale_temps(&self.tier_dir, SystemTime::now(), STALE_TEMP_AGE);
    }

    fn wake(&self, lane: Lane) -> &Condvar {
        match lane {
            Lane::Probe => &self.wake_probe,
            Lane::Image => &self.wake_image,
            Lane::Subprocess => &self.wake_subprocess,
        }
    }

    fn clear(&self, new_generation: u64) {
        self.generation.store(new_generation, Ordering::Release);
        let mut queues = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queues.probe.jobs.clear();
        queues.image.jobs.clear();
        queues.subprocess.jobs.clear();
    }

    fn shutdown(&self) {
        let mut queues = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queues.shutdown = true;
        queues.probe.jobs.clear();
        queues.image.jobs.clear();
        queues.subprocess.jobs.clear();
        self.wake_probe.notify_all();
        self.wake_image.notify_all();
        self.wake_subprocess.notify_all();
    }

    fn enqueue(self: &Arc<Self>, jobs: Vec<PoolJob>) {
        self.push_many(Lane::Probe, jobs);
    }

    fn push_many(self: &Arc<Self>, lane: Lane, jobs: Vec<PoolJob>) {
        let mut dropped = Vec::new();
        let (spawn_count, has_existing_workers) = {
            let mut queues = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if queues.shutdown {
                return;
            }
            let queue = queues.lane_mut(lane);
            for job in jobs {
                queue.jobs.push_back(job);
            }
            while queue.jobs.len() > MAX_QUEUED_JOBS {
                if let Some(evicted) = queue.jobs.pop_back() {
                    dropped.push(evicted);
                }
            }
            let existing = queue.live_workers;
            let desired = queue.jobs.len().min(queue.limit);
            let to_spawn = desired.saturating_sub(existing);
            queue.live_workers += to_spawn;
            (to_spawn, existing > 0)
        };
        for job in dropped {
            let _ = self.results_tx.try_send(PoolResult::Dropped {
                generation: job.generation,
                key: job.work.key,
            });
        }
        if has_existing_workers {
            self.wake(lane).notify_all();
        }
        for _ in 0..spawn_count {
            let pool = Arc::clone(self);
            let name = match lane {
                Lane::Probe => "stoa-thumb-probe",
                Lane::Image => "stoa-thumb-img",
                Lane::Subprocess => "stoa-thumb-sub",
            };
            if thread::Builder::new()
                .name(name.into())
                .spawn(move || pool.worker_loop(lane))
                .is_err()
            {
                let mut queues = self
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let queue = queues.lane_mut(lane);
                queue.live_workers = queue.live_workers.saturating_sub(1);
            }
        }
    }

    fn worker_loop(self: &Arc<Self>, lane: Lane) {
        self.ensure_dirs_once();
        loop {
            let job = {
                let mut queues = self
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                loop {
                    if queues.shutdown {
                        let queue = queues.lane_mut(lane);
                        queue.live_workers = queue.live_workers.saturating_sub(1);
                        return;
                    }
                    if let Some(job) = queues.lane_mut(lane).jobs.pop_front() {
                        break job;
                    }
                    let (guard, timeout) = self
                        .wake(lane)
                        .wait_timeout(queues, WORKER_IDLE_TIMEOUT)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    queues = guard;
                    if queues.shutdown
                        || (timeout.timed_out() && queues.lane_mut(lane).jobs.is_empty())
                    {
                        let queue = queues.lane_mut(lane);
                        queue.live_workers = queue.live_workers.saturating_sub(1);
                        return;
                    }
                }
            };
            if job.generation != self.generation.load(Ordering::Acquire) {
                continue;
            }
            match lane {
                Lane::Probe => self.handle_probe(job),
                Lane::Image | Lane::Subprocess => self.handle_generate(job),
            }
        }
    }

    fn handle_probe(self: &Arc<Self>, job: PoolJob) {
        let uri = file_uri(&job.work.source);
        let filename = format!("{}.png", job.work.key.cache_name());
        let cached = job.work.tier_dir.join(&filename);
        if matches_xdg_metadata(&cached, &uri, job.work.mtime, false) {
            let _ = self.results_tx.try_send(PoolResult::Resolved {
                generation: job.generation,
                key: job.work.key,
                status: ThumbnailStatus::Ready(cached.into()),
            });
            return;
        }
        let fail = job.work.fail_dir.join(&filename);
        if matches_xdg_metadata(&fail, &uri, job.work.mtime, true) {
            let _ = self.results_tx.try_send(PoolResult::Resolved {
                generation: job.generation,
                key: job.work.key,
                status: ThumbnailStatus::Failed,
            });
            return;
        }
        if job.generation != self.generation.load(Ordering::Acquire) {
            return;
        }
        let next_lane = if is_in_process_mime(&job.work.mime) {
            Lane::Image
        } else {
            Lane::Subprocess
        };
        self.push_many(next_lane, vec![job]);
    }

    fn handle_generate(&self, job: PoolJob) {
        if job.generation != self.generation.load(Ordering::Acquire) {
            return;
        }
        let uri = file_uri(&job.work.source);
        let status = generate_and_persist(&job.work, &uri);
        if job.generation == self.generation.load(Ordering::Acquire) {
            let _ = self.results_tx.try_send(PoolResult::Resolved {
                generation: job.generation,
                key: job.work.key,
                status,
            });
        }
    }
}

fn is_in_process_mime(mime: &str) -> bool {
    mime == "inode/directory" || mime.starts_with("image/")
}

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

fn generate_and_persist(work: &ThumbnailWork, uri: &str) -> ThumbnailStatus {
    match try_generate_and_persist(work, uri) {
        Ok(path) => ThumbnailStatus::Ready(path.into()),
        Err(failure) => {
            tracing::debug!("thumbnail unavailable for {:?}: {}", work.source, failure.error);
            if failure.persistent {
                mark_failed(&work.fail_dir, &work.key, uri, work.mtime);
            }
            ThumbnailStatus::Failed
        }
    }
}

fn try_generate_and_persist(work: &ThumbnailWork, uri: &str) -> Result<PathBuf, ProduceError> {
    let filename = format!("{}.png", work.key.cache_name());
    let cached = work.tier_dir.join(&filename);
    let mut temp = tempfile::Builder::new()
        .prefix(".stoa-thumb-")
        .suffix(".png")
        .tempfile_in(&work.tier_dir)
        .map_err(ProduceError::transient)?;

    let raw_bytes = match generate_bytes(&work.source, &work.mime, temp.path(), THUMB_SIZE)? {
        GeneratedPng::Bytes(bytes) => bytes,
        GeneratedPng::FileWritten => fs::read(temp.path()).map_err(ProduceError::transient)?,
    };
    let tagged = inject_xdg_text_chunks(&raw_bytes, uri, work.mtime, Some(&work.mime), false)
        .map_err(ProduceError::transient)?;

    temp.as_file_mut()
        .set_len(0)
        .map_err(ProduceError::transient)?;
    temp.seek(SeekFrom::Start(0))
        .map_err(ProduceError::transient)?;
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
        if !name.as_encoded_bytes().starts_with(b".stoa-thumb-") {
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

/// Fast zero-decode PNG `tEXt` chunk scanner. Walks chunk headers and seeks
/// past `IDAT` and unrelated chunks, finding XDG thumbnail metadata whether it
/// sits after `IHDR` (preferred) or before `IEND` (legacy cache files).
fn matches_xdg_metadata(
    path: &Path,
    uri: &str,
    mtime: i64,
    require_persistent_failure: bool,
) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut reader = BufReader::new(file);
    let mut sig = [0u8; 8];
    if reader.read_exact(&mut sig).is_err() || sig != *PNG_SIG {
        return false;
    }

    let mut uri_ok = false;
    let mut mtime_ok = false;
    let mut persistent = false;
    let mut header = [0u8; 8];

    while reader.read_exact(&mut header).is_ok() {
        let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        let chunk_type = &header[4..8];
        if chunk_type == b"IEND" {
            break;
        }
        if chunk_type == b"tEXt" && (len as usize) <= MAX_TEXT_CHUNK_LEN {
            let mut data = vec![0u8; len as usize];
            if reader.read_exact(&mut data).is_err() {
                return false;
            }
            if reader.seek(SeekFrom::Current(4)).is_err() {
                return false;
            }
            if let Some(sep) = data.iter().position(|&b| b == 0) {
                let key = &data[..sep];
                let val = &data[sep + 1..];
                if key == b"Thumb::URI" {
                    uri_ok = val == uri.as_bytes();
                } else if key == b"Thumb::MTime" {
                    mtime_ok = std::str::from_utf8(val)
                        .ok()
                        .and_then(|s| s.parse::<i64>().ok())
                        == Some(mtime);
                } else if key == FAILURE_TAG.as_bytes() {
                    persistent = val == b"1";
                }
            }
            if uri_ok && mtime_ok && (!require_persistent_failure || persistent) {
                return true;
            }
        } else if reader.seek(SeekFrom::Current(i64::from(len) + 4)).is_err() {
            return false;
        }
    }

    uri_ok && mtime_ok && (!require_persistent_failure || persistent)
}

/// Inserts XDG `tEXt` chunks immediately after `IHDR` so `png::Decoder::read_info`
/// and standard thumbnail readers see them without scanning past `IDAT`.
fn inject_xdg_text_chunks(
    png_bytes: &[u8],
    uri: &str,
    mtime: i64,
    mime: Option<&str>,
    persistent_failure: bool,
) -> io::Result<Vec<u8>> {
    if png_bytes.len() < PNG_IHDR_END
        || !png_bytes.starts_with(PNG_SIG)
        || &png_bytes[12..16] != b"IHDR"
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid PNG structure",
        ));
    }

    let mtime_str = mtime.to_string();
    let mut out = Vec::with_capacity(png_bytes.len() + 256);
    out.extend_from_slice(&png_bytes[..PNG_IHDR_END]);
    write_text_chunk(&mut out, b"Thumb::URI", uri.as_bytes());
    write_text_chunk(&mut out, b"Thumb::MTime", mtime_str.as_bytes());
    if let Some(mime) = mime {
        write_text_chunk(&mut out, b"Thumb::Mimetype", mime.as_bytes());
    }
    if persistent_failure {
        write_text_chunk(&mut out, FAILURE_TAG.as_bytes(), b"1");
    }
    out.extend_from_slice(&png_bytes[PNG_IHDR_END..]);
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
        let index = ((crc ^ u32::from(byte)) & 0xff) as usize;
        crc = (crc >> 8) ^ CRC32_TABLE[index];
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

enum GeneratedPng {
    Bytes(Vec<u8>),
    FileWritten,
}

fn generate_bytes(
    source: &Path,
    mime: &str,
    output: &Path,
    size: u32,
) -> Result<GeneratedPng, ProduceError> {
    if mime == "inode/directory" {
        let preview = folder_preview(source).ok_or_else(|| {
            ProduceError::persistent(io::Error::new(
                io::ErrorKind::NotFound,
                "folder contains no previewable image",
            ))
        })?;
        return generate_image_bytes(&preview, size)
            .map(GeneratedPng::Bytes)
            .or_else(|_| {
                ffmpeg_frame(&preview, output, size, false, false)
                    .map(|()| GeneratedPng::FileWritten)
            });
    }
    if mime.starts_with("image/") {
        return generate_image_bytes(source, size)
            .map(GeneratedPng::Bytes)
            .or_else(|_| {
                ffmpeg_frame(source, output, size, false, false)
                    .map(|()| GeneratedPng::FileWritten)
            });
    }
    if mime.starts_with("video/") {
        return ffmpeg_frame(source, output, size, true, false).map(|()| GeneratedPng::FileWritten);
    }
    if mime.starts_with("audio/") {
        return ffmpeg_frame(source, output, size, false, true).map(|()| GeneratedPng::FileWritten);
    }
    if mime == "application/pdf" {
        return pdf_first_page(source, output, size).map(|()| GeneratedPng::FileWritten);
    }
    Err(ProduceError::persistent(io::Error::new(
        io::ErrorKind::Unsupported,
        "no local thumbnail generator for this mime type",
    )))
}

fn generate_image_bytes(source: &Path, size: u32) -> Result<Vec<u8>, ProduceError> {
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
            _ => ProduceError::transient(io::Error::new(
                io::ErrorKind::InvalidData,
                error.to_string(),
            )),
        })?;
    let thumb = image.thumbnail(size, size);
    let mut raw = Vec::new();
    let encoder = PngEncoder::new_with_quality(&mut raw, CompressionType::Fast, FilterType::Sub);
    encoder
        .write_image(
            thumb.as_bytes(),
            thumb.width(),
            thumb.height(),
            thumb.color().into(),
        )
        .map_err(|error| ProduceError::transient(io::Error::other(error.to_string())))?;
    Ok(raw)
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
        .filter_map(|entry| {
            let name = entry.file_name();
            if name.as_encoded_bytes().starts_with(b".") {
                return None;
            }
            let path = entry.path();
            crate::display::mime_from_name(&path)
                .is_some_and(|m| m.starts_with("image/"))
                .then_some(path)
        })
        .collect();
    candidates.sort();
    candidates.into_iter().find(|path| path.is_file())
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
    let mut poll_ms = 2u64;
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
            None => {
                thread::sleep(Duration::from_millis(poll_ms));
                poll_ms = (poll_ms * 2).min(25);
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_png() -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("header");
        writer.write_image_data(&[0]).expect("image data");
        writer.finish().expect("finish");
        bytes
    }

    #[test]
    fn xdg_chunks_sit_before_idat_and_match_read_info() {
        let raw = minimal_png();
        let uri = "file:///tmp/photo.jpg";
        let tagged = inject_xdg_text_chunks(&raw, uri, 12345, Some("image/jpeg"), false)
            .expect("inject");

        let decoder = png::Decoder::new(std::io::Cursor::new(&tagged))
            .read_info()
            .expect("read_info");
        let texts = &decoder.info().uncompressed_latin1_text;
        assert!(
            texts
                .iter()
                .any(|c| c.keyword == "Thumb::URI" && c.text == uri)
        );
        assert!(
            texts
                .iter()
                .any(|c| c.keyword == "Thumb::MTime" && c.text == "12345")
        );

        let file = tempfile::NamedTempFile::new().expect("tempfile");
        fs::write(file.path(), &tagged).expect("write");
        assert!(matches_xdg_metadata(file.path(), uri, 12345, false));
        assert!(!matches_xdg_metadata(file.path(), uri, 99999, false));
        assert!(!matches_xdg_metadata(file.path(), uri, 12345, true));
    }

    #[test]
    fn matches_legacy_post_idat_text_chunks() {
        let raw = minimal_png();
        let iend = b"\x00\x00\x00\x00IEND\xae\x42\x60\x82";
        let uri = "file:///tmp/legacy.png";
        let mut legacy = Vec::new();
        legacy.extend_from_slice(&raw[..raw.len() - iend.len()]);
        write_text_chunk(&mut legacy, b"Thumb::URI", uri.as_bytes());
        write_text_chunk(&mut legacy, b"Thumb::MTime", b"77");
        write_text_chunk(&mut legacy, FAILURE_TAG.as_bytes(), b"1");
        legacy.extend_from_slice(iend);

        let file = tempfile::NamedTempFile::new().expect("tempfile");
        fs::write(file.path(), &legacy).expect("write");
        assert!(matches_xdg_metadata(file.path(), uri, 77, false));
        assert!(matches_xdg_metadata(file.path(), uri, 77, true));
    }

    #[test]
    fn folder_preview_skips_hidden_and_non_images() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(dir.path().join(".hidden.png"), b"").expect("hidden");
        fs::write(dir.path().join("notes.txt"), b"").expect("txt");
        fs::write(dir.path().join("b.jpg"), b"").expect("jpg");
        fs::write(dir.path().join("a.png"), b"").expect("png");
        assert_eq!(folder_preview(dir.path()), Some(dir.path().join("a.png")));
    }
}
