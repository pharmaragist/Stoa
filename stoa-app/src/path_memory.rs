//! Remembered navigation paths, restored across sessions.
//!
//! The current folder and both history stacks are stored as one small TOML
//! document. Reading happens off the foreground during startup; writing uses
//! the same debounced, last-write-wins background task as settings and sort
//! preferences.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::BackgroundExecutor;
use serde::{Deserialize, Serialize};

use crate::nav::HistoryState;
use crate::pathcode;

const PATHS_FILE: &str = "paths.toml";
const WRITE_DEBOUNCE: Duration = Duration::from_millis(250);

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PathFile {
    #[serde(default)]
    current: Option<String>,
    #[serde(default)]
    back: Vec<String>,
    #[serde(default)]
    forward: Vec<String>,
}

#[derive(Clone)]
pub struct PathMemory {
    path: PathBuf,
    write_epoch: Arc<AtomicU64>,
    write_lock: Arc<Mutex<()>>,
}

impl PathMemory {
    pub fn default_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("stoa")
            .join(PATHS_FILE)
    }

    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            write_epoch: Arc::new(AtomicU64::new(0)),
            write_lock: Arc::new(Mutex::new(())),
        }
    }

    /// Reads the remembered history. Intended to run off the foreground.
    pub fn read(path: &Path) -> Option<HistoryState<PathBuf>> {
        let contents = fs::read_to_string(path).ok()?;
        let file = toml::from_str::<PathFile>(&contents).ok()?;
        decode_file(file)
    }

    pub fn remember(&self, state: HistoryState<PathBuf>, executor: &BackgroundExecutor) {
        let bytes = match encode_file(&state) {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::warn!("failed to encode navigation history: {error}");
                return;
            }
        };
        let epoch = self.write_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let epoch_handle = self.write_epoch.clone();
        let lock = self.write_lock.clone();
        let path = self.path.clone();
        let timer = executor.clone();
        executor
            .spawn(async move {
                timer.timer(WRITE_DEBOUNCE).await;
                let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if epoch_handle.load(Ordering::SeqCst) != epoch {
                    return;
                }
                if let Err(error) = write_file(&path, &bytes) {
                    tracing::warn!("failed to save navigation history: {error}");
                }
            })
            .detach();
    }

    /// Discards remembered paths and invalidates any queued write. Used when
    /// the user opts out of remembering paths.
    pub fn forget(&self, executor: &BackgroundExecutor) {
        let epoch = self.write_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let epoch_handle = self.write_epoch.clone();
        let lock = self.write_lock.clone();
        let path = self.path.clone();
        let timer = executor.clone();
        executor
            .spawn(async move {
                timer.timer(WRITE_DEBOUNCE).await;
                let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if epoch_handle.load(Ordering::SeqCst) != epoch {
                    return;
                }
                let _ = fs::remove_file(path.with_extension("tmp"));
                if let Err(error) = fs::remove_file(&path)
                    && error.kind() != io::ErrorKind::NotFound
                {
                    tracing::warn!("failed to clear navigation history: {error}");
                }
            })
            .detach();
    }
}

fn encode_file(state: &HistoryState<PathBuf>) -> io::Result<Vec<u8>> {
    let file = PathFile {
        current: Some(pathcode::encode(&state.current)),
        back: state.back.iter().map(|path| pathcode::encode(path)).collect(),
        forward: state
            .forward
            .iter()
            .map(|path| pathcode::encode(path))
            .collect(),
    };
    toml::to_string_pretty(&file)
        .map(String::into_bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn decode_file(file: PathFile) -> Option<HistoryState<PathBuf>> {
    let current = pathcode::decode(file.current.as_deref()?)?;
    if current.as_os_str().is_empty() {
        return None;
    }
    let back = file
        .back
        .iter()
        .filter_map(|encoded| pathcode::decode(encoded))
        .collect();
    let forward = file
        .forward
        .iter()
        .filter_map(|encoded| pathcode::decode(encoded))
        .collect();
    Some(HistoryState {
        back,
        current,
        forward,
    })
}

fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("tmp");
    fs::write(&temp, bytes)?;
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    use super::*;

    #[test]
    fn history_round_trips_exact_paths() {
        let odd = PathBuf::from(OsString::from_vec(vec![b'/', b't', b'm', b'p', 0xff, b'x']));
        let state = HistoryState {
            back: vec![PathBuf::from("/home"), odd.clone()],
            current: PathBuf::from("/home/docs"),
            forward: vec![PathBuf::from("/home/downloads")],
        };
        let bytes = encode_file(&state).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        let decoded = decode_file(toml::from_str(&text).unwrap()).unwrap();
        assert_eq!(decoded, state);
    }

    #[test]
    fn missing_or_invalid_current_is_rejected() {
        assert!(decode_file(PathFile::default()).is_none());
        let invalid = PathFile {
            current: Some("%zz".to_owned()),
            ..Default::default()
        };
        assert!(decode_file(invalid).is_none());
    }
}
