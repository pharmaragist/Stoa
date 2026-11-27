mod service;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::Action;
use gpui::App;
use gpui::KeyBinding;
use gpui::KeyBindingContextPredicate;
use gpui::Keystroke;
use gpui::OperatingSystem;
use gpui::SharedString;
use gpui::Unbind;
use gpui::Window;
use serde::Deserialize;
use thiserror::Error;

use crate::actions;

pub use service::KeymapService;
pub use service::RELOAD_POLL_INTERVAL;

pub const DEFAULT_KEYMAP: &str = include_str!("defaults.toml");
pub const UNBIND_ACTION: &str = "stoa::Unbind";

pub fn canonical_action_name(name: &str) -> Option<SharedString> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let bare = trimmed.rsplit("::").next().unwrap_or(trimmed);
    if bare.eq_ignore_ascii_case("unbind") || bare.eq_ignore_ascii_case("noaction") {
        return Some(SharedString::from(UNBIND_ACTION));
    }
    if let Some(canonical) = actions::canonical_name(bare) {
        return Some(canonical);
    }
    if let Some(canonical) = actions::ACTION_NAMES.iter().copied().find(|name| {
        let name = *name;
        name.strip_prefix("stoa::")
            .unwrap_or(name)
            .eq_ignore_ascii_case(bare)
    }) {
        return Some(SharedString::from(canonical));
    }
    let alias = match bare.to_ascii_lowercase().as_str() {
        "goparent" | "parent" => "GoToParent",
        "goback" | "back" => "GoBack",
        "goforward" | "forward" => "GoForward",
        "openlocation" | "locationbar" => "OpenLocation",
        "search" | "beginfilter" => "StartFilter",
        "focusnext" => "MoveDown",
        "focusprevious" => "MoveUp",
        "newfolder" => "CreateFolder",
        "delete" => "DeletePermanently",
        "preview" => "TogglePreview",
        "sortbykind" => "SortByType",
        "confirmrename" => "Confirm",
        "cancelrename" => "Cancel",
        _ => return None,
    };
    actions::canonical_name(alias)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum KeymapContext {
    Global,
    List,
    Search,
    Location,
    Dialog,
}

impl KeymapContext {
    pub const ALL: [Self; 5] = [
        Self::Global,
        Self::List,
        Self::Search,
        Self::Location,
        Self::Dialog,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::List => "list",
            Self::Search => "search",
            Self::Location => "location",
            Self::Dialog => "dialog",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|context| context.as_str() == value)
    }

    pub fn key_context(self) -> gpui::KeyContext {
        gpui::KeyContext::parse(self.as_str()).expect("static key context")
    }

    pub fn predicate(self) -> Option<Rc<KeyBindingContextPredicate>> {
        match self {
            Self::Global => None,
            other => Some(Rc::new(
                KeyBindingContextPredicate::parse(other.as_str()).expect("static predicate"),
            )),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct BindingSpec {
    pub context: KeymapContext,
    pub key: SharedString,
    pub action: SharedString,
}

impl BindingSpec {
    pub fn new(context: KeymapContext, key: &str, action: &str) -> Result<Self, KeymapError> {
        let key = normalize_key(key)?;
        let action = canonical_action_name(action)
            .ok_or_else(|| KeymapError::UnknownAction(action.to_owned()))?;
        Ok(Self {
            context,
            key: SharedString::from(key),
            action,
        })
    }

    pub fn canonical_action(&self) -> SharedString {
        canonical_action_name(self.action.as_ref()).unwrap_or_else(|| self.action.clone())
    }

    pub fn gpu_action(&self) -> Result<Box<dyn Action>, KeymapError> {
        let action = self.canonical_action();
        actions::action_by_name(action.as_ref())
            .ok_or_else(|| KeymapError::UnknownAction(action.to_string()))
    }

    pub fn gpu_binding(&self, cx: &App) -> Result<KeyBinding, KeymapError> {
        self.build_gpu_binding(self.gpu_action()?, cx)
    }

    pub fn gpu_unbinding(&self, cx: &App) -> Result<KeyBinding, KeymapError> {
        self.build_gpu_binding(Box::new(Unbind(self.canonical_action())), cx)
    }

    fn build_gpu_binding(
        &self,
        action: Box<dyn Action>,
        cx: &App,
    ) -> Result<KeyBinding, KeymapError> {
        KeyBinding::load(
            self.key.as_ref(),
            action,
            self.context.predicate(),
            false,
            None,
            cx,
        )
        .map_err(|error| KeymapError::InvalidKey {
            key: self.key.to_string(),
            reason: error.to_string(),
        })
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Keymap {
    bindings: Vec<BindingSpec>,
}

impl Keymap {
    pub fn defaults() -> Self {
        Self::from_toml(DEFAULT_KEYMAP).expect("embedded default keymap is valid")
    }

    pub fn from_toml(source: &str) -> Result<Self, KeymapError> {
        let bindings = parse_bindings(source)?;
        Ok(Self { bindings })
    }

    pub fn load(path: &Path) -> Result<Self, KeymapError> {
        let defaults = Self::defaults();
        match fs::read_to_string(path) {
            Ok(source) => Ok(Self::merged(&defaults, &Self::from_toml(&source)?)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(defaults),
            Err(error) => Err(KeymapError::Read {
                path: path.to_path_buf(),
                source: error,
            }),
        }
    }

    pub fn reload_from_path(&mut self, path: &Path) -> Result<bool, KeymapError> {
        let next = Self::load(path)?;
        if next.bindings == self.bindings {
            return Ok(false);
        }
        *self = next;
        Ok(true)
    }

    pub fn merged(defaults: &Self, user: &Self) -> Self {
        let mut bindings = defaults.bindings.clone();
        for binding in &mut bindings {
            binding.action = binding.canonical_action();
        }
        for user_binding in &user.bindings {
            let action = user_binding.canonical_action();
            let user_is_global = user_binding.context == KeymapContext::Global;
            bindings.retain(|binding| {
                if binding.key.as_ref() != user_binding.key.as_ref() {
                    return true;
                }
                if user_is_global {
                    return false;
                }
                binding.context != user_binding.context
            });
            let shadowed_by_global = bindings.iter().any(|binding| {
                binding.context == KeymapContext::Global
                    && binding.key.as_ref() == user_binding.key.as_ref()
            });
            if !shadowed_by_global && action.as_ref() != UNBIND_ACTION {
                let mut binding = user_binding.clone();
                binding.action = action;
                bindings.push(binding);
            }
        }
        Self { bindings }
    }

    pub fn bindings(&self) -> impl ExactSizeIterator<Item = &BindingSpec> {
        self.bindings.iter()
    }

    pub fn binding_for_key(&self, key: &str, context: KeymapContext) -> Option<&BindingSpec> {
        let key = normalize_key(key).ok()?;
        self.bindings
            .iter()
            .find(|binding| {
                binding.key.as_ref() == key.as_str() && binding.context == KeymapContext::Global
            })
            .or_else(|| {
                self.bindings.iter().find(|binding| {
                    binding.key.as_ref() == key.as_str() && binding.context == context
                })
            })
    }

    pub fn binding_for_keystroke(
        &self,
        keystroke: &Keystroke,
        context: KeymapContext,
    ) -> Option<&BindingSpec> {
        let key = keystroke
            .unparse(OperatingSystem::Linux)
            .to_ascii_lowercase();
        self.binding_for_key(&key, context)
    }

    pub fn action_for_key(&self, key: &str, context: KeymapContext) -> Option<SharedString> {
        let action = self.binding_for_key(key, context)?.canonical_action();
        (action.as_ref() != UNBIND_ACTION).then_some(action)
    }

    pub fn action_for_keystroke(
        &self,
        keystroke: &Keystroke,
        context: KeymapContext,
    ) -> Option<SharedString> {
        let action = self
            .binding_for_keystroke(keystroke, context)?
            .canonical_action();
        (action.as_ref() != UNBIND_ACTION).then_some(action)
    }

    pub fn dispatch_keystroke(
        &self,
        keystroke: &Keystroke,
        context: KeymapContext,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let Some(binding) = self.binding_for_keystroke(keystroke, context) else {
            return false;
        };
        window.prevent_default();
        let action_name = binding.canonical_action();
        if action_name.as_ref() != UNBIND_ACTION
            && let Some(action) = actions::action_by_name(action_name.as_ref())
        {
            window.dispatch_action(action, cx);
        }
        true
    }

    pub fn gpu_bindings(&self, cx: &App) -> Result<Vec<KeyBinding>, KeymapError> {
        let active = |binding: &BindingSpec| binding.canonical_action().as_ref() != UNBIND_ACTION;
        self.bindings
            .iter()
            .filter(|binding| binding.context != KeymapContext::Global && active(binding))
            .chain(
                self.bindings
                    .iter()
                    .filter(|binding| binding.context == KeymapContext::Global && active(binding)),
            )
            .map(|binding| binding.gpu_binding(cx))
            .collect()
    }

    pub fn gpu_unbindings_from(
        &self,
        previous: &Self,
        cx: &App,
    ) -> Result<Vec<KeyBinding>, KeymapError> {
        previous
            .bindings
            .iter()
            .filter(|old| {
                !self.bindings.iter().any(|new| {
                    new.key.as_ref() == old.key.as_ref()
                        && new.context == old.context
                        && new.canonical_action() == old.canonical_action()
                })
            })
            .filter(|binding| binding.canonical_action().as_ref() != UNBIND_ACTION)
            .map(|binding| binding.gpu_unbinding(cx))
            .collect()
    }

    pub fn install_gpu_bindings(&self, cx: &mut App) -> Result<(), KeymapError> {
        let bindings = self.gpu_bindings(cx)?;
        cx.bind_keys(bindings);
        Ok(())
    }

    pub fn replace_gpu_bindings(&self, previous: &Self, cx: &mut App) -> Result<(), KeymapError> {
        let bindings = self.gpu_bindings(cx)?;
        let unbindings = self.gpu_unbindings_from(previous, cx)?;
        cx.bind_keys(unbindings);
        cx.bind_keys(bindings);
        cx.refresh_windows();
        Ok(())
    }

    pub fn shortcut_labels(&self, action_name: &str, context: KeymapContext) -> Vec<SharedString> {
        let Some(canonical) = canonical_action_name(action_name) else {
            return Vec::new();
        };
        if canonical.as_ref() == UNBIND_ACTION {
            return Vec::new();
        }
        let mut labels = Vec::new();
        for binding in &self.bindings {
            let shadowed_by_global = binding.context != KeymapContext::Global
                && self.bindings.iter().any(|global| {
                    global.context == KeymapContext::Global
                        && global.key.as_ref() == binding.key.as_ref()
                });
            if !shadowed_by_global
                && binding.canonical_action() == canonical
                && (binding.context == context || binding.context == KeymapContext::Global)
            {
                let label = key_label(binding.key.as_ref());
                if !labels.contains(&label) {
                    labels.push(label);
                }
            }
        }
        labels
    }

    pub fn shortcut_label(
        &self,
        action_name: &str,
        context: KeymapContext,
    ) -> Option<SharedString> {
        self.shortcut_labels(action_name, context)
            .into_iter()
            .next()
    }
}

#[derive(Debug, Error)]
pub enum KeymapError {
    #[error("keymap version {found} is not supported, expected {expected}")]
    UnsupportedVersion { found: u32, expected: u32 },
    #[error("unknown keymap action `{0}`")]
    UnknownAction(String),
    #[error("unknown keymap context `{0}`")]
    UnknownContext(String),
    #[error("invalid keymap key `{key}`: {reason}")]
    InvalidKey { key: String, reason: String },
    #[error("duplicate keymap binding for `{key}` in `{context}`: `{first}` and `{second}`")]
    DuplicateBinding {
        key: String,
        context: &'static str,
        first: String,
        second: String,
    },
    #[error(
        "overlapping keymap binding for `{key}`: `{first}` in `{first_context}` and `{second}` in `{second_context}`"
    )]
    OverlappingBinding {
        key: String,
        first: String,
        first_context: &'static str,
        second: String,
        second_context: &'static str,
    },
    #[error("cannot read keymap `{path}`: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot parse keymap: {0}")]
    Parse(#[from] toml::de::Error),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawKeymap {
    #[serde(default = "current_version")]
    version: u32,
    #[serde(default)]
    global: BTreeMap<String, String>,
    #[serde(default)]
    list: BTreeMap<String, String>,
    #[serde(default)]
    search: BTreeMap<String, String>,
    #[serde(default)]
    location: BTreeMap<String, String>,
    #[serde(default)]
    dialog: BTreeMap<String, String>,
}

fn current_version() -> u32 {
    1
}

fn parse_bindings(source: &str) -> Result<Vec<BindingSpec>, KeymapError> {
    let raw: RawKeymap = toml::from_str(source)?;
    if raw.version != 1 {
        return Err(KeymapError::UnsupportedVersion {
            found: raw.version,
            expected: 1,
        });
    }
    let tables = [
        (KeymapContext::Global, &raw.global),
        (KeymapContext::List, &raw.list),
        (KeymapContext::Search, &raw.search),
        (KeymapContext::Location, &raw.location),
        (KeymapContext::Dialog, &raw.dialog),
    ];
    let mut bindings = Vec::new();
    for (context, table) in tables {
        for (key, action) in table {
            bindings.push(BindingSpec::new(context, key, action)?);
        }
    }
    for (index, first) in bindings.iter().enumerate() {
        for second in bindings.iter().skip(index + 1) {
            if first.key != second.key || !contexts_overlap(first.context, second.context) {
                continue;
            }
            if first.context == second.context {
                return Err(KeymapError::DuplicateBinding {
                    key: first.key.to_string(),
                    context: first.context.as_str(),
                    first: first.action.to_string(),
                    second: second.action.to_string(),
                });
            }
            return Err(KeymapError::OverlappingBinding {
                key: first.key.to_string(),
                first: first.action.to_string(),
                first_context: first.context.as_str(),
                second: second.action.to_string(),
                second_context: second.context.as_str(),
            });
        }
    }
    Ok(bindings)
}

fn contexts_overlap(first: KeymapContext, second: KeymapContext) -> bool {
    first == second || first == KeymapContext::Global || second == KeymapContext::Global
}

fn normalize_key(source: &str) -> Result<String, KeymapError> {
    let mut parts = Vec::new();
    for component in source.split_whitespace() {
        let component = component.to_ascii_lowercase();
        let keystroke =
            Keystroke::parse_with_os(&component, OperatingSystem::Linux).map_err(|error| {
                KeymapError::InvalidKey {
                    key: source.to_owned(),
                    reason: error.to_string(),
                }
            })?;
        parts.push(
            keystroke
                .unparse(OperatingSystem::Linux)
                .to_ascii_lowercase(),
        );
    }
    if parts.is_empty() {
        return Err(KeymapError::InvalidKey {
            key: source.to_owned(),
            reason: "expected at least one keystroke".to_owned(),
        });
    }
    Ok(parts.join(" "))
}

pub fn key_label(key: &str) -> SharedString {
    let parts: Vec<String> = key
        .split_whitespace()
        .map(
            |component| match Keystroke::parse_with_os(component, OperatingSystem::Linux) {
                Ok(keystroke) => {
                    let mut label = String::new();
                    if keystroke.modifiers.function {
                        label.push_str("Fn+");
                    }
                    if keystroke.modifiers.control {
                        label.push_str("Ctrl+");
                    }
                    if keystroke.modifiers.platform {
                        label.push_str("Super+");
                    }
                    if keystroke.modifiers.alt {
                        label.push_str("Alt+");
                    }
                    if keystroke.modifiers.shift {
                        label.push_str("Shift+");
                    }
                    label.push_str(&key_name(&keystroke.key));
                    label
                }
                Err(_) => component.to_owned(),
            },
        )
        .collect();
    SharedString::from(parts.join(" "))
}

fn key_name(key: &str) -> String {
    match key {
        "space" => "Space".to_owned(),
        "enter" => "Enter".to_owned(),
        "escape" => "Esc".to_owned(),
        "backspace" => "Backspace".to_owned(),
        "delete" => "Del".to_owned(),
        "up" => "Up".to_owned(),
        "down" => "Down".to_owned(),
        "left" => "Left".to_owned(),
        "right" => "Right".to_owned(),
        key if key.strip_prefix('f').is_some_and(|digits| {
            !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
        }) =>
        {
            key.to_uppercase()
        }
        key if key.len() == 1 => key.to_uppercase(),
        key => key.to_owned(),
    }
}

pub fn user_keymap_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("stoa")
        .join("keymap.toml")
}

pub fn write_default_user_keymap(path: &Path) -> Result<(), KeymapError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| KeymapError::Read {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let temporary = path.with_extension("keymap.toml.tmp");
    fs::write(&temporary, DEFAULT_KEYMAP).map_err(|source| KeymapError::Read {
        path: temporary.clone(),
        source,
    })?;
    fs::rename(&temporary, path).map_err(|source| KeymapError::Read {
        path: path.to_path_buf(),
        source,
    })
}
