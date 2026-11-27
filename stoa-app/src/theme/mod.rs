mod component;
mod tokens;
mod watch;

pub use tokens::{
    Color, ColorRoles, EasingKind, Elevation, ElevationTokens, MotionTokens, Rem, ShapeTokens,
    SpacingTokens, TextStyle, ThemeMetrics, TokenSet, TokenSets, TypeScale, parse_token_overrides,
};

use anyhow::{Result, bail};
use gpui::{App, ElementId, Global, Pixels, SharedString};
use gpui_component::{Theme, ThemeMode};
use std::fmt::Display;
use std::path::{Path, PathBuf};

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
    last_error: Option<SharedString>,
}

impl Global for ThemeState {}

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

pub fn init(cx: &mut App) -> Result<(), ThemeError> {
    init_with_path(cx, default_token_path())
}

pub fn init_with_path(cx: &mut App, path: impl Into<PathBuf>) -> Result<(), ThemeError> {
    let path = path.into();
    let (loaded, requested_mode, load_error) = load(&path);
    let theme_mode = requested_mode.unwrap_or(ThemeMode::Dark);
    Theme::change(theme_mode, None, cx);
    let state_error = load_error
        .as_ref()
        .map(|error| SharedString::from(error.to_string()));
    install(cx, path.clone(), loaded, theme_mode, state_error);
    let watch_result = watch::watch(path, cx);
    if let Err(error) = &watch_result {
        record_error(cx, error);
    }
    match (load_error, watch_result) {
        (Some(error), _) => Err(error),
        (None, Err(error)) => Err(error),
        (None, Ok(())) => Ok(()),
    }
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
}

pub fn reload(cx: &mut App) -> Result<(), ThemeError> {
    let (path, theme_mode) = {
        let state = cx.global::<ThemeState>();
        (state.token_path.clone(), state.mode)
    };
    let (loaded, _requested_mode, error) = load(&path);
    let unchanged = {
        let state = cx.global::<ThemeState>();
        state.sets == loaded.sets
            && state.source == loaded.source
            && state.last_error.is_none()
            && error.is_none()
    };
    if unchanged {
        return Ok(());
    }
    install(cx, path, loaded, theme_mode, None);
    if let Some(error) = error {
        record_error(cx, &error);
        return Err(error);
    }
    Ok(())
}

pub(crate) fn record_error(cx: &mut App, error: impl Display) {
    let message = SharedString::from(error.to_string());
    if cx.has_global::<ThemeState>() {
        cx.global_mut::<ThemeState>().last_error = Some(message);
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
        Err(error) if is_not_found(path, &error) => (
            Loaded {
                sets: TokenSets::default(),
                source: TokenSource::Bundled,
            },
            None,
            None,
        ),
        Err(error) => (
            Loaded {
                sets: TokenSets::default(),
                source: TokenSource::Bundled,
            },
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
    cx.set_global(ThemeState {
        sets: sets.clone(),
        mode: theme_mode,
        source: loaded.source,
        token_path: path,
        last_error,
    });
    component::apply(cx, &sets, theme_mode);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests;
