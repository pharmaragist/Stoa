mod component;
mod tokens;
mod watch;

pub use component::{
    apply_kde_font, resolve_fonts, set_reduced_motion, sync_window_rem_size, type_root_px,
};
pub use tokens::{
    Color, ColorRoles, EasingKind, Elevation, ElevationTokens, MotionTokens, Rem, ShapeTokens,
    SpacingTokens, TextStyle, ThemeMetrics, TokenSet, TokenSets, TypeScale, parse_token_overrides,
};
pub use watch::watch;

use anyhow::{Result, bail};
use gpui::{App, ElementId, Global, Pixels, SharedString};
use gpui_component::{ActiveTheme as _, SemanticThemeTokens, Theme, ThemeMode};
use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ThemeError {
    #[error("token file {path:?}: {message}")]
    Load { path: PathBuf, message: String },
    #[error("token watcher for {path:?}: {message}")]
    Watch { path: PathBuf, message: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenSource {
    Bundled,
    File(PathBuf),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThemeState {
    pub sets: TokenSets,
    pub mode: ThemeMode,
    pub source: TokenSource,
    pub token_path: PathBuf,
    pub semantic: SemanticThemeTokens,
    last_error: Option<SharedString>,
}

/// Authoritative semantic tokens for Stoa views.
///
/// `gpui_component::Theme::semantic_tokens()` reconstructs `TypographyTokens`
/// and `SpacingTokens` from hardcoded defaults, discarding Stoa's M3 scale,
/// line heights, and token overrides. Reading through this helper keeps every
/// view aligned with `Theme::font_size` and the window rem root.
pub fn semantic_tokens(cx: &App) -> SemanticThemeTokens {
    cx.try_global::<ThemeState>()
        .map(|state| state.semantic.clone())
        .unwrap_or_else(|| cx.theme().semantic_tokens())
}

impl Global for ThemeState {}

/// Loads are scheduled from the foreground; results install only while their
/// generation is still current. Watch registration has its own generation in
/// `watch`, which supersedes older watchers independently of token loads.
static LOAD_GENERATION: AtomicU64 = AtomicU64::new(1);

fn begin_load() -> u64 {
    LOAD_GENERATION
        .fetch_add(1, Ordering::Relaxed)
        .wrapping_add(1)
}

fn is_current_load(cx: &App, generation: u64, path: &Path) -> bool {
    generation == LOAD_GENERATION.load(Ordering::Relaxed)
        && cx
            .try_global::<ThemeState>()
            .is_some_and(|state| state.token_path.as_path() == path)
}

impl ThemeState {
    pub fn tokens(&self) -> &TokenSet {
        match self.mode {
            ThemeMode::Light => &self.sets.light,
            ThemeMode::Dark => &self.sets.dark,
        }
    }

    pub fn colors(&self) -> &ColorRoles {
        &self.tokens().colors
    }

    pub fn spacing(&self) -> &SpacingTokens {
        &self.tokens().spacing
    }

    pub fn shape(&self) -> &ShapeTokens {
        &self.tokens().shape
    }

    pub fn typography(&self) -> &TypeScale {
        &self.tokens().typography
    }

    pub fn metrics(&self) -> ThemeMetrics {
        self.tokens().metrics()
    }

    pub fn px(&self, value: Rem, cx: &App) -> Pixels {
        value.to_pixels(cx)
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn take_error(&mut self) -> Option<SharedString> {
        self.last_error.take()
    }

    pub fn element_id(&self, name: &'static str) -> ElementId {
        theme_element_id(name)
    }
}

pub trait StoaTheme {
    fn stoa_theme(&self) -> &ThemeState;
}

impl StoaTheme for App {
    fn stoa_theme(&self) -> &ThemeState {
        self.global::<ThemeState>()
    }
}

pub fn rem(value: f32) -> Rem {
    Rem(value)
}

pub fn theme_element_id(name: &'static str) -> ElementId {
    ElementId::Name(SharedString::new_static(name))
}

pub fn default_token_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("stoa")
        .join("tokens.toml")
}

pub fn parse_token_file(path: &Path) -> Result<(TokenSets, Option<ThemeMode>)> {
    let content = std::fs::read_to_string(path)?;
    let patch: toml::Value = toml::from_str(&content)?;
    let mode = match patch.get("mode") {
        None => None,
        Some(toml::Value::String(value)) => match value.as_str() {
            "light" => Some(ThemeMode::Light),
            "dark" => Some(ThemeMode::Dark),
            other => bail!("unknown theme mode: {other}"),
        },
        Some(_) => bail!("theme mode must be a string"),
    };
    let sets = TokenSets::default().merge(&patch)?;
    Ok((sets, mode))
}

pub fn mode(cx: &App) -> ThemeMode {
    cx.try_global::<ThemeState>()
        .map(|state| state.mode)
        .unwrap_or_else(|| component::mode(cx))
}

pub fn init_theme(cx: &mut App) -> Result<(), ThemeError> {
    init_with_path(cx, default_token_path())
}

/// Startup renders from bundled tokens with no filesystem access. The token
/// file is read and parsed on the background executor, and watcher setup is
/// dispatched there too; both report through the guarded foreground completion.
pub fn init_with_path(cx: &mut App, path: impl Into<PathBuf>) -> Result<(), ThemeError> {
    let path = path.into();
    // Name installed families before the initial mode change so neither it nor
    // the later token install asks GPUI to resolve a missing font again.
    component::resolve_fonts(cx);
    Theme::change(ThemeMode::Dark, None, cx);
    install(cx, path.clone(), Loaded::bundled(), ThemeMode::Dark, None);
    schedule_load(cx, path.clone());
    watch::watch(path, cx)
}

pub fn set_mode(cx: &mut App, theme_mode: ThemeMode) {
    let (sets, source, token_path, last_error) = {
        let state = cx.global::<ThemeState>();
        (
            state.sets.clone(),
            state.source.clone(),
            state.token_path.clone(),
            state.last_error.clone(),
        )
    };
    install(
        cx,
        token_path,
        Loaded { sets, source },
        theme_mode,
        last_error,
    );
    cx.refresh_windows();
}

/// Schedule a token read and parse off the foreground. The caller keeps the
/// same `Result`-shaped API; errors are recorded in the accepted completion.
pub fn reload(cx: &mut App) -> Result<(), ThemeError> {
    let path = cx.global::<ThemeState>().token_path.clone();
    schedule_load(cx, path);
    Ok(())
}

fn schedule_load(cx: &mut App, path: PathBuf) {
    let generation = begin_load();
    let guard_path = path.clone();
    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move { load(&path) })
            .await;
        cx.update(|cx| {
            if !is_current_load(cx, generation, &guard_path) {
                return;
            }
            apply_load(cx, guard_path.clone(), result);
        });
    })
    .detach();
}

fn apply_load(
    cx: &mut App,
    path: PathBuf,
    (loaded, requested_mode, error): (Loaded, Option<ThemeMode>, Option<ThemeError>),
) {
    let mode = requested_mode.unwrap_or_else(|| mode(cx));
    let last_error = error
        .as_ref()
        .map(|error| SharedString::from(error.to_string()));
    // A malformed file with the same state is already reflected globally; do
    // not reinstall tokens or refresh windows again.
    let unchanged = {
        let state = cx.global::<ThemeState>();
        state.sets == loaded.sets
            && state.source == loaded.source
            && state.token_path == path
            && state.last_error == last_error
    };
    if unchanged {
        return;
    }
    install(cx, path, loaded, mode, last_error);
    cx.refresh_windows();
}

pub(crate) fn record_error(cx: &mut App, error: impl Display) {
    let message = SharedString::from(error.to_string());
    if cx.has_global::<ThemeState>() {
        let state = cx.global_mut::<ThemeState>();
        if state.last_error.as_deref() == Some(message.as_ref()) {
            return;
        }
        state.last_error = Some(message);
        cx.refresh_windows();
    } else {
        tracing::error!("{message}");
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Loaded {
    sets: TokenSets,
    source: TokenSource,
}

impl Loaded {
    fn bundled() -> Self {
        Self {
            sets: TokenSets::default(),
            source: TokenSource::Bundled,
        }
    }
}

fn load(path: &Path) -> (Loaded, Option<ThemeMode>, Option<ThemeError>) {
    match parse_token_file(path) {
        Ok((sets, mode)) => (
            Loaded {
                sets,
                source: TokenSource::File(path.to_path_buf()),
            },
            mode,
            None,
        ),
        Err(error) if is_not_found(path, &error) => (Loaded::bundled(), None, None),
        Err(error) => (
            Loaded::bundled(),
            None,
            Some(ThemeError::Load {
                path: path.to_path_buf(),
                message: error.to_string(),
            }),
        ),
    }
}

fn is_not_found(path: &Path, error: &anyhow::Error) -> bool {
    !path.exists()
        && error
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
}

fn install(
    cx: &mut App,
    path: PathBuf,
    loaded: Loaded,
    theme_mode: ThemeMode,
    last_error: Option<SharedString>,
) {
    let sets = loaded.sets;
    let semantic = component::apply(cx, &sets, theme_mode);
    cx.set_global(ThemeState {
        sets: sets.clone(),
        mode: theme_mode,
        source: loaded.source,
        token_path: path,
        semantic,
        last_error,
    });
    let colors = match theme_mode {
        ThemeMode::Light => sets.light.colors,
        ThemeMode::Dark => sets.dark.colors,
    };
    crate::system_icons::sync_theme(cx, &colors);
}

#[cfg(test)]
mod tests;
