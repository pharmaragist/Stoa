use std::cell::RefCell;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::BackgroundExecutor;
use serde::{Deserialize, Serialize};

use crate::list::ViewMode;

const APP_ID: &str = "stoa";
const SETTINGS_FILE: &str = "settings.toml";

pub(crate) const DEFAULT_LIST_ICON_SCALE: f32 = 1.0;
const MIN_LIST_ICON_SCALE: f32 = 0.5;
const MAX_LIST_ICON_SCALE: f32 = 1.5;
pub(crate) const DEFAULT_GRID_ICON_SCALE: f32 = 1.0;
const MIN_GRID_ICON_SCALE: f32 = 0.5;
const MAX_GRID_ICON_SCALE: f32 = 6.0;
pub(crate) const SCALE_STEP: f32 = 0.05;

pub const LIST_ICON_VISIBILITY_MIN_SCALE: f32 = 0.6;

pub(crate) const DEFAULT_SIDEBAR_WIDTH_STEPS: f32 = 10.0;
const MIN_SIDEBAR_WIDTH_STEPS: f32 = 6.0;
const MAX_SIDEBAR_WIDTH_STEPS: f32 = 16.0;

pub(crate) const DEFAULT_PREVIEW_WIDTH_STEPS: f32 = 14.0;
const MIN_PREVIEW_WIDTH_STEPS: f32 = 8.0;
const MAX_PREVIEW_WIDTH_STEPS: f32 = 24.0;
pub(crate) const PREVIEW_WIDTH_STEP: f32 = 1.0;
pub(crate) const SIDEBAR_WIDTH_STEP: f32 = 1.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PreviewMode {
    Disabled,
    #[default]
    OnDemand,
    Always,
}

impl PreviewMode {
    pub const ALL: [Self; 3] = [Self::Disabled, Self::OnDemand, Self::Always];

    pub fn label(self) -> &'static str {
        match self {
            Self::Disabled => "Disabled",
            Self::OnDemand => "On demand",
            Self::Always => "Always",
        }
    }

    pub fn is_enabled(self) -> bool {
        self != Self::Disabled
    }
}

fn clamp_list_scale(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(MIN_LIST_ICON_SCALE, MAX_LIST_ICON_SCALE)
    } else {
        DEFAULT_LIST_ICON_SCALE
    }
}

fn clamp_grid_scale(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(MIN_GRID_ICON_SCALE, MAX_GRID_ICON_SCALE)
    } else {
        DEFAULT_GRID_ICON_SCALE
    }
}

fn clamp_sidebar_width(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(MIN_SIDEBAR_WIDTH_STEPS, MAX_SIDEBAR_WIDTH_STEPS)
    } else {
        DEFAULT_SIDEBAR_WIDTH_STEPS
    }
}

fn clamp_preview_width(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(MIN_PREVIEW_WIDTH_STEPS, MAX_PREVIEW_WIDTH_STEPS)
    } else {
        DEFAULT_PREVIEW_WIDTH_STEPS
    }
}

fn temp_path(path: &Path) -> PathBuf {
    let Some(name) = path.file_name() else {
        return path.with_extension("tmp");
    };
    let mut temp = OsString::from(".");
    temp.push(name);
    temp.push(".tmp");
    path.with_file_name(temp)
}

fn default_show_folder_thumbnails() -> bool {
    false
}

fn default_search_skip_heavy_dirs() -> bool {
    true
}

fn default_show_status_bar() -> bool {
    true
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SettingsSnapshot {
    pub show_icons: bool,
    pub show_thumbnails: bool,
    #[serde(default = "default_show_folder_thumbnails")]
    pub show_folder_thumbnails: bool,
    #[serde(alias = "icon_size_scale")]
    pub list_icon_size_scale: f32,
    pub grid_icon_size_scale: f32,
    pub view_mode: ViewMode,
    pub sidebar_width: f32,
    #[serde(default = "default_true")]
    pub auto_collapse_sidebar: bool,
    pub always_show_breadcrumbs: bool,
    pub show_hidden: bool,
    #[serde(default = "default_show_status_bar")]
    pub show_status_bar: bool,
    #[serde(default = "default_true")]
    pub auto_open_operations: bool,
    #[serde(default = "default_true")]
    pub auto_close_operations: bool,
    pub preview_mode: PreviewMode,
    pub preview_width: f32,
    pub remember_paths: bool,
    pub reduced_motion: bool,
    #[serde(default = "default_search_skip_heavy_dirs")]
    pub search_skip_heavy_dirs: bool,
    pub search_skip_hidden: bool,
}

impl Default for SettingsSnapshot {
    fn default() -> Self {
        Self {
            show_icons: true,
            show_thumbnails: false,
            show_folder_thumbnails: false,
            list_icon_size_scale: DEFAULT_LIST_ICON_SCALE,
            grid_icon_size_scale: DEFAULT_GRID_ICON_SCALE,
            view_mode: ViewMode::List,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH_STEPS,
            auto_collapse_sidebar: true,
            always_show_breadcrumbs: false,
            show_hidden: false,
            show_status_bar: true,
            auto_open_operations: true,
            auto_close_operations: true,
            preview_mode: PreviewMode::OnDemand,
            preview_width: DEFAULT_PREVIEW_WIDTH_STEPS,
            remember_paths: true,
            reduced_motion: false,
            search_skip_heavy_dirs: true,
            search_skip_hidden: false,
        }
    }
}

impl SettingsSnapshot {
    fn clamped(mut self) -> Self {
        self.list_icon_size_scale = clamp_list_scale(self.list_icon_size_scale);
        self.grid_icon_size_scale = clamp_grid_scale(self.grid_icon_size_scale);
        self.sidebar_width = clamp_sidebar_width(self.sidebar_width);
        self.preview_width = clamp_preview_width(self.preview_width);
        self
    }

    pub fn icon_size_scale(self) -> f32 {
        match self.view_mode {
            ViewMode::List => self.list_icon_size_scale,
            ViewMode::Grid => self.grid_icon_size_scale,
        }
    }

    pub fn active_scale_mut(&mut self) -> &mut f32 {
        match self.view_mode {
            ViewMode::List => &mut self.list_icon_size_scale,
            ViewMode::Grid => &mut self.grid_icon_size_scale,
        }
    }
}

#[derive(Clone)]
pub struct SettingsStore {
    path: PathBuf,
    values: Rc<RefCell<SettingsSnapshot>>,
    write_epoch: Arc<AtomicU64>,
    write_lock: Arc<Mutex<()>>,
}

impl SettingsStore {
    pub fn default_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(APP_ID)
            .join(SETTINGS_FILE)
    }

    fn from_values(path: PathBuf, values: SettingsSnapshot) -> Self {
        Self {
            path,
            values: Rc::new(RefCell::new(values.clamped())),
            write_epoch: Arc::new(AtomicU64::new(0)),
            write_lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn read_snapshot(path: &Path) -> SettingsSnapshot {
        let candidate = if path.exists() {
            Some(path.to_path_buf())
        } else if path == Self::default_path() {
            dirs::config_dir().map(|dir| dir.join(APP_ID).join(SETTINGS_FILE))
        } else {
            None
        };

        candidate
            .and_then(|file| fs::read_to_string(file).ok())
            .and_then(|content| toml::from_str::<SettingsSnapshot>(&content).ok())
            .unwrap_or_default()
            .clamped()
    }

    pub fn deferred() -> Self {
        Self::from_values(Self::default_path(), SettingsSnapshot::default())
    }

    pub fn snapshot(&self) -> SettingsSnapshot {
        *self.values.borrow()
    }

    pub fn is_dirty(&self) -> bool {
        self.write_epoch.load(Ordering::SeqCst) > 0
    }

    pub fn encoded(&self) -> io::Result<Vec<u8>> {
        toml::to_string_pretty(&*self.values.borrow())
            .map(String::into_bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    pub fn write_encoded(path: &Path, bytes: &[u8]) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temp = temp_path(path);
        fs::write(&temp, bytes)?;
        if let Err(error) = fs::rename(&temp, path) {
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
        Ok(())
    }

    pub fn update(&self, next: SettingsSnapshot) {
        *self.values.borrow_mut() = next.clamped();
    }

    pub fn queue_write(&self, executor: &BackgroundExecutor) {
        let bytes = match self.encoded() {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::warn!("failed to encode settings: {error}");
                return;
            }
        };
        let epoch = self.write_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let epoch_handle = self.write_epoch.clone();
        let lock = self.write_lock.clone();
        let path = self.path.clone();
        executor
            .spawn(async move {
                let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if epoch_handle.load(Ordering::SeqCst) != epoch {
                    return;
                }
                if let Err(error) = Self::write_encoded(&path, &bytes) {
                    tracing::warn!("failed to save settings: {error}");
                }
            })
            .detach();
    }

    pub fn queue_write_debounced(&self, executor: &BackgroundExecutor) {
        const DEBOUNCE: Duration = Duration::from_millis(250);
        let bytes = match self.encoded() {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::warn!("failed to encode settings: {error}");
                return;
            }
        };
        let epoch = self.write_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let epoch_handle = self.write_epoch.clone();
        let lock = self.write_lock.clone();
        let path = self.path.clone();
        let timer_executor = executor.clone();
        executor
            .spawn(async move {
                timer_executor.timer(DEBOUNCE).await;
                let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if epoch_handle.load(Ordering::SeqCst) != epoch {
                    return;
                }
                if let Err(error) = Self::write_encoded(&path, &bytes) {
                    tracing::warn!("failed to save settings: {error}");
                }
            })
            .detach();
    }

    pub fn save(&self) -> io::Result<()> {
        let bytes = self.encoded()?;
        self.write_epoch.fetch_add(1, Ordering::SeqCst);
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Self::write_encoded(&self.path, &bytes)
    }

    pub fn step_icon_size_scale(&self, direction: i8) -> SettingsSnapshot {
        let mut next = self.snapshot();
        *next.active_scale_mut() += SCALE_STEP * direction as f32;
        self.update(next);
        self.snapshot()
    }
}
