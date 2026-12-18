use super::*;

use crate::dbus::{DbusRequest, Query, QueryReply};

pub(super) struct PendingSelection {
    dir: PathBuf,
    paths: Vec<PathBuf>,
    properties: bool,
}

/// Routes a D-Bus request from the background service thread onto the GPUI
/// foreground. Queries always receive an answer so callers never hang.
pub fn handle_dbus_request(cx: &mut App, request: DbusRequest) {
    match request {
        DbusRequest::Query { query, reply } => {
            let fallback = QueryReply::default_for(&query);
            let answer = active_workspace(cx)
                .and_then(|(handle, workspace)| {
                    handle
                        .update(cx, |_, window, cx| {
                            workspace.update(cx, |workspace, cx| {
                                workspace.answer_dbus_query(query, window, cx)
                            })
                        })
                        .ok()
                })
                .unwrap_or(fallback);
            let _ = reply.send(answer);
        }
        request => {
            let Some((handle, workspace)) = active_workspace(cx) else {
                return;
            };
            let _ = handle.update(cx, |_, window, cx| {
                let _ = workspace
                    .update(cx, |workspace, cx| workspace.handle_request(request, window, cx));
            });
        }
    }
}

fn active_workspace(cx: &mut App) -> Option<(AnyWindowHandle, Entity<Workspace>)> {
    let handle = cx.active_window().or_else(|| cx.windows().first().copied())?;
    let workspace = handle
        .update(cx, |root, _, cx| {
            root.downcast::<gpui_component::Root>()
                .ok()
                .and_then(|root| root.read(cx).view().clone().downcast::<Workspace>().ok())
        })
        .ok()??;
    Some((handle, workspace))
}

impl Workspace {
    fn handle_request(
        &mut self,
        request: DbusRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request {
            DbusRequest::OpenDirectories(paths) => {
                self.open_directories_from_dbus(paths, window, cx);
            }
            DbusRequest::ShowItems(paths) => {
                self.show_items_from_dbus(paths, false, window, cx);
            }
            DbusRequest::ShowItemProperties(paths) => {
                self.show_items_from_dbus(paths, true, window, cx);
            }
            DbusRequest::Trash(paths) => {
                if !paths.is_empty() {
                    self.enqueue_operation(Operation::Trash { paths }, window, cx);
                }
            }
            DbusRequest::ActivateWindow => window.activate_window(),
            DbusRequest::PasteIntoFolder => self.paste(window, cx),
            DbusRequest::CloseWindow => window.remove_window(),
            DbusRequest::Query { .. } => {}
        }
    }

    fn answer_dbus_query(&self, query: Query, window: &Window, cx: &App) -> QueryReply {
        match query {
            Query::IsActiveWindow => QueryReply::Bool(window.is_window_active()),
            Query::IsUrlOpen(path) => QueryReply::Bool(self.url_is_open(&path, cx)),
            Query::IsItemVisible(path) => QueryReply::Bool(self.item_is_visible(&path, cx)),
            Query::SortOrder(path) => {
                let options = self.list.read(cx).options();
                let (key, direction) = if self.list.read(cx).path() == path.as_path() {
                    (options.sort_key, options.sort_direction)
                } else {
                    self.list
                        .read(cx)
                        .sort_preference(&path)
                        .unwrap_or((SortKey::Name, SortDirection::Ascending))
                };
                QueryReply::SortOrder {
                    role: crate::dbus::dolphin_sort_role(key).to_owned(),
                    order: direction.as_str().to_owned(),
                }
            }
        }
    }

    fn url_is_open(&self, path: &Path, cx: &App) -> bool {
        self.current_dir(cx) == path
            || self
                .tabs
                .tabs()
                .iter()
                .any(|tab| tab.path() == path)
    }

    fn item_is_visible(&self, path: &Path, cx: &App) -> bool {
        let list = self.list.read(cx);
        path.parent() == Some(list.path())
            && list.entries().iter().any(|entry| entry.path == path)
    }

    fn open_directories_from_dbus(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut dirs = Vec::new();
        for path in paths {
            if path.is_dir() && !dirs.contains(&path) {
                dirs.push(path);
            }
        }
        let Some(first) = dirs.first().cloned() else {
            return;
        };
        let existing = self
            .tabs
            .tabs()
            .iter()
            .position(|tab| tab.path() == first.as_path());
        if let Some(index) = existing {
            self.select_tab(index, window, cx);
        } else if self.current_dir(cx) != first {
            self.apply_nav_command(NavCommand::NavigateToPath(first), window, cx);
        }
        let anchor = self.tabs.active_index();
        for dir in dirs.into_iter().skip(1) {
            if self
                .tabs
                .tabs()
                .iter()
                .any(|tab| tab.path() == dir.as_path())
            {
                continue;
            }
            let current = self.nav.read(cx).history_state();
            self.tabs.set_active_history(current);
            self.tabs.open_path(dir);
            self.activate_active_tab(cx);
        }
        if self.tabs.active_index() != anchor {
            self.select_tab(anchor, window, cx);
        }
        self.focus_list(window, cx);
        window.activate_window();
    }

    fn show_items_from_dbus(
        &mut self,
        paths: Vec<PathBuf>,
        properties: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut items: Vec<PathBuf> = Vec::new();
        let mut parent: Option<PathBuf> = None;
        for path in paths {
            if path == Path::new("/") || path.as_os_str().is_empty() {
                continue;
            }
            let Some(dir) = path.parent() else {
                continue;
            };
            match &parent {
                None => parent = Some(dir.to_path_buf()),
                Some(first) if first == dir => {}
                Some(_) => continue,
            }
            if !items.contains(&path) {
                items.push(path);
            }
        }
        let Some(dir) = parent else {
            return;
        };
        if !dir.is_dir() {
            return;
        }
        if self.current_dir(cx) != dir {
            self.apply_nav_command(NavCommand::NavigateToPath(dir.clone()), window, cx);
        }
        let selected = self.select_paths(&items, cx);
        if selected == 0 {
            self.pending_selection = Some(PendingSelection {
                dir,
                paths: items,
                properties,
            });
        } else if properties {
            self.open_properties(window, cx);
        }
        self.focus_list(window, cx);
        window.activate_window();
    }

    fn select_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) -> usize {
        let keys: Vec<EntryKey> = {
            let list = self.list.read(cx);
            list.entries()
                .iter()
                .filter(|entry| paths.iter().any(|path| path == &entry.path))
                .map(EntryKey::from_entry)
                .collect()
        };
        let count = keys.len();
        if count > 0 {
            self.list
                .update(cx, |list, cx| list.restore_keys(keys, cx));
        }
        count
    }

    /// Applies a selection requested by D-Bus once the listing has arrived.
    pub(super) fn resolve_pending_selection(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_selection.take() else {
            return;
        };
        if self.current_dir(cx) != pending.dir {
            return;
        }
        let (empty, has_error) = {
            let list = self.list.read(cx);
            (list.entries().is_empty(), list.error().is_some())
        };
        if empty && !has_error {
            self.pending_selection = Some(pending);
            return;
        }
        let selected = self.select_paths(&pending.paths, cx);
        if pending.properties && selected > 0 {
            let this = cx.entity().downgrade();
            let window = self.window;
            defer_with_window(cx, window, this, |this, window, cx| {
                this.open_properties(window, cx);
            });
        }
    }
}
