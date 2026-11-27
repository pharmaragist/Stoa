mod component;
mod tokens;
mod watch;

pub use tokens::{
    Color, ColorRoles, EasingKind, Elevation, ElevationTokens, MotionTokens, Rem, ShapeTokens,
    TextStyle, TokenSet, TokenSets, TypeScale, parse_token_overrides,
};

use anyhow::Result;
use gpui::{App, ElementId, Global, SharedString};
use gpui_component::ThemeMode;
use std::path::{Path, PathBuf};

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

pub fn parse_token_file(path: &Path) -> Result<TokenSets> {
    let content = std::fs::read_to_string(path)?;
    parse_token_overrides(&content)
}

pub fn init(cx: &mut App) {
    init_with_path(cx, default_token_path());
}

pub fn init_with_path(cx: &mut App, path: impl Into<PathBuf>) {
    let path = path.into();
    let loaded = load(&path);
    let mode = component::mode(cx);
    component::set_mode(cx, mode);
    install(cx, loaded, mode);
    watch::watch(path, cx);
}

#[derive(Debug, Clone, PartialEq)]
struct Loaded {
    sets: TokenSets,
    source: TokenSource,
}

fn load(path: &Path) -> Loaded {
    match parse_token_file(path) {
        Ok(sets) => Loaded {
            sets,
            source: TokenSource::File(path.to_path_buf()),
        },
        Err(error) => {
            if !path.exists()
                && error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
            {
                tracing::debug!("token file not found, using bundled defaults");
            } else {
                tracing::warn!("token file {}: {error}", path.display());
            }
            Loaded {
                sets: TokenSets::default(),
                source: TokenSource::Bundled,
            }
        }
    }
}

fn install(cx: &mut App, loaded: Loaded, mode: ThemeMode) {
    let sets = loaded.sets;
    cx.set_global(ThemeState {
        sets: sets.clone(),
        mode,
        source: loaded.source,
    });
    component::apply(cx, &sets, mode);
    cx.refresh_windows();
}

pub(crate) fn reload(cx: &mut App) {
    let path = match &cx.global::<ThemeState>().source {
        TokenSource::File(path) => path.clone(),
        TokenSource::Bundled => default_token_path(),
    };
    let loaded = load(&path);
    let current = cx.global::<ThemeState>();
    if current.sets == loaded.sets && current.source == loaded.source {
        return;
    }
    let mode = current.mode;
    install(cx, loaded, mode);
}

#[cfg(test)]
mod tests;
