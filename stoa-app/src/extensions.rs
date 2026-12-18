//! Reusable extension points for optional integrations.
//!
//! Extensions run discovery and actions off the foreground and publish one
//! snapshot consumed by both the sidebar and the file context menu. New
//! integrations implement [`Extension`] and register with
//! [`ExtensionRegistry::register`]; UI code stays plugin-agnostic.

use std::path::PathBuf;
use std::sync::RwLock;

use crate::kde_connect::KdeConnectExtension;

/// A sidebar entry contributed by an extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionSidebarItem {
    pub id: String,
    pub label: String,
    pub icon: String,
    pub path: Option<PathBuf>,
}

/// One invocable entry inside an extension context-menu submenu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionMenuEntry {
    pub label: String,
    pub command: String,
    pub icon: Option<String>,
}

/// A context-menu submenu contributed by an extension for item targets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionMenu {
    pub plugin: String,
    pub label: String,
    pub entries: Vec<ExtensionMenuEntry>,
}

/// Latest discovery result published by one extension.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtensionSnapshot {
    pub items: Vec<ExtensionSidebarItem>,
    pub menus: Vec<ExtensionMenu>,
}

/// A sidebar section contributed by an extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionSidebarSection {
    pub plugin: String,
    pub title: String,
    pub items: Vec<ExtensionSidebarItem>,
}

/// An optional integration with Stoa.
///
/// All methods may block on D-Bus or other services and therefore run on the
/// background executor. `open` handles activation of a sidebar item (for
/// example mounting a share and returning its local path); `run` executes a
/// context-menu command against selected paths.
pub trait Extension: Send + Sync {
    fn id(&self) -> &'static str;
    fn sidebar_title(&self) -> &'static str;
    fn refresh(&self) -> ExtensionSnapshot;
    fn open(&self, item_id: &str) -> Result<PathBuf, String>;
    fn run(&self, command: &str, paths: &[PathBuf]) -> Result<String, String>;
}

#[derive(Clone)]
struct RegisteredSnapshot {
    plugin: String,
    title: String,
    snapshot: ExtensionSnapshot,
}

/// Owns the registered extensions and their shared discovery snapshot.
pub struct ExtensionRegistry {
    plugins: Vec<Box<dyn Extension>>,
    snapshot: RwLock<Vec<RegisteredSnapshot>>,
}

impl ExtensionRegistry {
    pub fn new() -> Self {
        Self {
            plugins: Vec::new(),
            snapshot: RwLock::new(Vec::new()),
        }
    }

    /// The registered integrations that ship with Stoa.
    pub fn builtin() -> Self {
        let mut registry = Self::new();
        registry.register(KdeConnectExtension);
        registry
    }

    pub fn register(&mut self, plugin: impl Extension + 'static) {
        self.plugins.push(Box::new(plugin));
    }

    /// Runs every extension's discovery. Call on the background executor,
    /// never from a foreground context or render path.
    pub fn refresh(&self) {
        let next: Vec<RegisteredSnapshot> = self
            .plugins
            .iter()
            .map(|plugin| RegisteredSnapshot {
                plugin: plugin.id().to_owned(),
                title: plugin.sidebar_title().to_owned(),
                snapshot: plugin.refresh(),
            })
            .collect();
        *self
            .snapshot
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = next;
    }

    pub fn sidebar_sections(&self) -> Vec<ExtensionSidebarSection> {
        let snapshots = self
            .snapshot
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        snapshots
            .iter()
            .filter(|entry| !entry.snapshot.items.is_empty())
            .map(|entry| ExtensionSidebarSection {
                plugin: entry.plugin.clone(),
                title: entry.title.clone(),
                items: entry.snapshot.items.clone(),
            })
            .collect()
    }

    pub fn menus(&self) -> Vec<ExtensionMenu> {
        let snapshots = self
            .snapshot
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        snapshots
            .iter()
            .flat_map(|entry| entry.snapshot.menus.iter().cloned())
            .filter(|menu| !menu.entries.is_empty())
            .collect()
    }

    pub fn open(&self, plugin: &str, item_id: &str) -> Result<PathBuf, String> {
        self.plugin(plugin)?.open(item_id)
    }

    pub fn run(&self, plugin: &str, command: &str, paths: &[PathBuf]) -> Result<String, String> {
        self.plugin(plugin)?.run(command, paths)
    }

    fn plugin(&self, id: &str) -> Result<&dyn Extension, String> {
        self.plugins
            .iter()
            .find(|plugin| plugin.id() == id)
            .map(|plugin| plugin.as_ref())
            .ok_or_else(|| format!("Unknown extension '{id}'"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestExtension;

    impl Extension for TestExtension {
        fn id(&self) -> &'static str {
            "test"
        }

        fn sidebar_title(&self) -> &'static str {
            "Test"
        }

        fn refresh(&self) -> ExtensionSnapshot {
            ExtensionSnapshot {
                items: vec![ExtensionSidebarItem {
                    id: "one".to_owned(),
                    label: "One".to_owned(),
                    icon: "test-icon".to_owned(),
                    path: Some(PathBuf::from("/tmp/one")),
                }],
                menus: vec![ExtensionMenu {
                    plugin: "test".to_owned(),
                    label: "Test actions".to_owned(),
                    entries: vec![ExtensionMenuEntry {
                        label: "Do it".to_owned(),
                        command: "do-it".to_owned(),
                        icon: None,
                    }],
                }],
            }
        }

        fn open(&self, item_id: &str) -> Result<PathBuf, String> {
            Ok(PathBuf::from(format!("/tmp/{item_id}")))
        }

        fn run(&self, command: &str, paths: &[PathBuf]) -> Result<String, String> {
            Ok(format!("{command}:{}", paths.len()))
        }
    }

    #[test]
    fn registry_publishes_shared_snapshot_and_dispatches_actions() {
        let mut registry = ExtensionRegistry::new();
        registry.register(TestExtension);
        registry.refresh();
        let sections = registry.sidebar_sections();
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].plugin, "test");
        assert_eq!(sections[0].title, "Test");
        assert_eq!(sections[0].items[0].label, "One");
        let menus = registry.menus();
        assert_eq!(menus.len(), 1);
        assert_eq!(menus[0].entries[0].command, "do-it");
        assert_eq!(
            registry.open("test", "two").unwrap(),
            PathBuf::from("/tmp/two")
        );
        assert_eq!(
            registry
                .run("test", "do-it", &[PathBuf::from("/a"), PathBuf::from("/b")])
                .unwrap(),
            "do-it:2"
        );
        assert!(registry.open("missing", "one").is_err());
    }
}
