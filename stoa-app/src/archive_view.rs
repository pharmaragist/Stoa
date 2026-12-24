use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyWindowHandle, App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable,
    FontWeight, ImageSource, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    Render, Resource, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, img,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, Size, h_flex};
use stoa_core::api::EntryKind;

use crate::actions::Cancel as CancelDialogAction;
use crate::archive;
use crate::chrome::defer_with_window;
use crate::dialogs::open_alert_dialog;

type CloseCallback = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

struct TreeNode {
    name: SharedString,
    full_path: SharedString,
    is_dir: bool,
    icon: Resource,
    children: BTreeMap<String, TreeNode>,
}

struct VisibleRow {
    depth: usize,
    name: SharedString,
    full_path: SharedString,
    is_dir: bool,
    expanded: bool,
    icon: Resource,
}

fn node_icon(name: &str, is_dir: bool) -> Resource {
    if is_dir {
        Resource::Embedded(crate::list::icon_path(EntryKind::Directory, "", name))
    } else {
        let mime = crate::display::mime_essence(Path::new(name));
        Resource::Embedded(crate::list::icon_path(EntryKind::File, &mime, name))
    }
}

fn build_tree(items: &[String]) -> BTreeMap<String, TreeNode> {
    let mut root: BTreeMap<String, TreeNode> = BTreeMap::new();
    for raw in items {
        let trimmed = raw.trim().trim_start_matches("./");
        if trimmed.is_empty() {
            continue;
        }
        let trailing_slash = trimmed.ends_with('/');
        let parts: Vec<&str> = trimmed
            .trim_end_matches('/')
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        if parts.is_empty() {
            continue;
        }
        let mut map = &mut root;
        let mut prefix = String::new();
        for (i, part) in parts.iter().enumerate() {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            let is_last = i + 1 == parts.len();
            let is_dir = !is_last || trailing_slash;
            let entry = map.entry((*part).to_owned()).or_insert_with(|| TreeNode {
                name: SharedString::from((*part).to_owned()),
                full_path: SharedString::from(prefix.clone()),
                is_dir,
                icon: node_icon(part, is_dir),
                children: BTreeMap::new(),
            });
            if is_dir && !entry.is_dir {
                entry.is_dir = true;
                entry.icon = node_icon(part, true);
            }
            map = &mut entry.children;
        }
    }
    root
}

fn flatten_tree(
    nodes: &BTreeMap<String, TreeNode>,
    expanded: &HashSet<SharedString>,
    depth: usize,
    out: &mut Vec<VisibleRow>,
) {
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for node in nodes.values() {
        if node.is_dir {
            dirs.push(node);
        } else {
            files.push(node);
        }
    }
    for node in dirs.into_iter().chain(files) {
        let is_expanded = node.is_dir && expanded.contains(&node.full_path);
        out.push(VisibleRow {
            depth,
            name: node.name.clone(),
            full_path: node.full_path.clone(),
            is_dir: node.is_dir,
            expanded: is_expanded,
            icon: node.icon.clone(),
        });
        if is_expanded {
            flatten_tree(&node.children, expanded, depth + 1, out);
        }
    }
}

pub struct ArchiveView {
    path: PathBuf,
    title: SharedString,
    window: AnyWindowHandle,
    tree: Option<Result<BTreeMap<String, TreeNode>, SharedString>>,
    expanded: HashSet<SharedString>,
    visible_rows: Vec<VisibleRow>,
    total_count: Option<usize>,
    extracting: bool,
    extract_input: Option<(Entity<InputState>, Subscription)>,
    focus_handle: FocusHandle,
    on_close: Option<CloseCallback>,
    closed: bool,
}

impl ArchiveView {
    pub fn new(
        path: PathBuf,
        window: &mut Window,
        cx: &mut App,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Entity<Self> {
        let title = path
            .file_name()
            .map(|s| SharedString::from(s.to_string_lossy().into_owned()))
            .unwrap_or_else(|| SharedString::new_static("Archive"));
        let handle = window.window_handle();
        cx.new(|cx| {
            let mut this = Self {
                path: path.clone(),
                title,
                window: handle,
                tree: None,
                expanded: HashSet::new(),
                visible_rows: Vec::new(),
                total_count: None,
                extracting: false,
                extract_input: None,
                focus_handle: cx.focus_handle(),
                on_close: Some(Rc::new(on_close)),
                closed: false,
            };
            this.spawn_list(cx);
            this
        })
    }

    fn rebuild_visible(&mut self) {
        self.visible_rows.clear();
        if let Some(Ok(tree)) = &self.tree {
            flatten_tree(tree, &self.expanded, 0, &mut self.visible_rows);
        }
    }

    fn toggle_dir(&mut self, path: SharedString, cx: &mut Context<Self>) {
        if !self.expanded.remove(&path) {
            self.expanded.insert(path);
        }
        self.rebuild_visible();
        cx.notify();
    }

    fn spawn_list(&mut self, cx: &mut Context<Self>) {
        let path = self.path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let items = archive::list_entries(&path)?;
                    let count = items.len();
                    let tree = build_tree(&items);
                    Ok::<_, String>((count, tree))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((count, tree)) => {
                        this.total_count = Some(count);
                        // Auto-expand a single top-level root folder so contents are immediately visible.
                        if tree.len() == 1
                            && let Some(only) = tree.values().next()
                            && only.is_dir
                        {
                            this.expanded.insert(only.full_path.clone());
                        }
                        this.tree = Some(Ok(tree));
                        this.rebuild_visible();
                    }
                    Err(err) => {
                        this.tree = Some(Err(SharedString::from(err)));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_extract_to(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.extracting {
            return;
        }
        let default_dest = archive::default_extract_destination(&self.path)
            .to_string_lossy()
            .into_owned();
        let archive_path = self.path.clone();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx)
                .placeholder(SharedString::new_static("Destination folder…"))
                .default_value(default_dest.clone());
            state.set_selected_range(0..default_dest.len(), cx);
            state
        });
        let subscription =
            cx.subscribe(&input, move |this: &mut Self, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let raw = input.read(cx).value().to_string();
                    if let Some(dest) = archive::expand_destination(&raw, &archive_path) {
                        this.extract_input = None;
                        this.extract_to(dest, cx);
                    }
                }
            });
        input.update(cx, |state, cx| state.focus(window, cx));
        self.extract_input = Some((input, subscription));
        cx.notify();
    }

    fn extract_here(&mut self, cx: &mut Context<Self>) {
        let destination = archive::default_extract_destination(&self.path);
        self.extract_to(destination, cx);
    }

    fn extract_to(&mut self, destination: PathBuf, cx: &mut Context<Self>) {
        if self.extracting {
            return;
        }
        let path = self.path.clone();
        let handle = self.window;
        self.extracting = true;
        self.extract_input = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { archive::extract_to(&path, &destination) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.extracting = false;
                cx.notify();
                if let Err(message) = result {
                    let weak = cx.entity().downgrade();
                    defer_with_window(cx, handle, weak, move |_, window, cx| {
                        open_alert_dialog(
                            window,
                            cx,
                            SharedString::new_static("Extract failed"),
                            SharedString::from(message),
                            |_, _| {},
                        );
                    });
                }
            });
        })
        .detach();
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        self.closed = true;
        cx.notify();
        if let Some(on_close) = self.on_close.take() {
            on_close(window, cx);
        }
    }
}

impl Focusable for ArchiveView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ArchiveView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = crate::theme::semantic_tokens(cx);
        let spacing = &tokens.spacing;
        let hover = tokens.colors.muted.alpha(0.55);
        let icon_size = tokens.typography.xl.size;
        let chevron_size = tokens.typography.md.size;
        let subtitle: SharedString = match self.total_count {
            Some(1) => SharedString::new_static("1 item"),
            Some(n) => SharedString::from(format!("{n} items")),
            None => SharedString::new_static("Reading archive…"),
        };

        let extract_row = self.extract_input.as_ref().map(|(input, _)| {
            let input_entity = input.clone();
            let path_confirm = self.path.clone();
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(spacing.xs)
                .child(
                    div()
                        .w_full()
                        .pb(spacing.xs)
                        .border_b(spacing.hairline)
                        .border_color(tokens.colors.border)
                        .child(
                            Input::new(input)
                                .appearance(false)
                                .bordered(false)
                                .focus_bordered(false)
                                .with_size(Size::Medium)
                                .px_0()
                                .w_full(),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap(spacing.xs)
                        .child(
                            Button::new("archive-extract-cancel")
                                .label("Cancel")
                                .ghost()
                                .rounded_full()
                                .with_size(Size::Medium)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.extract_input = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("archive-extract-confirm")
                                .label("Extract")
                                .primary()
                                .rounded_full()
                                .with_size(Size::Medium)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    let raw = input_entity.read(cx).value().to_string();
                                    if let Some(dest) =
                                        archive::expand_destination(&raw, &path_confirm)
                                    {
                                        this.extract_to(dest, cx);
                                    }
                                })),
                        ),
                )
        });

        let list_body = match &self.tree {
            None => div()
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .text_size(tokens.typography.md.size)
                .text_color(tokens.colors.muted_foreground)
                .child("Loading archive…")
                .into_any_element(),
            Some(Err(_)) => crate::chrome::placeholder(
                &tokens,
                gpui_kit_assets::IconName::TriangleAlert,
                "Unable to read archive",
                "Check that the archive is valid.",
            )
            .into_any_element(),
            Some(Ok(tree)) if tree.is_empty() => crate::chrome::placeholder(
                &tokens,
                gpui_kit_assets::IconName::Folder,
                "Empty archive",
                "This archive contains no files.",
            )
            .into_any_element(),
            Some(Ok(_)) => {
                let count = self.visible_rows.len();
                div()
                    .id("archive-view-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(self.visible_rows.iter().enumerate().map(|(index, row)| {
                        let show_sep = index + 1 < count;
                        let indent = spacing.md * (row.depth as f32);
                        let toggle_path = row.full_path.clone();
                        let is_dir = row.is_dir;
                        let chevron = if row.expanded {
                            gpui_kit_assets::IconName::ChevronDown.path()
                        } else {
                            gpui_kit_assets::IconName::ChevronRight.path()
                        };
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .child(
                                h_flex()
                                    .id(("archive-tree-row", index))
                                    .w_full()
                                    .items_center()
                                    .gap(spacing.sm)
                                    .pl(spacing.xs + indent)
                                    .pr(spacing.xs)
                                    .py(spacing.sm)
                                    .rounded(tokens.radius.sm)
                                    .when(is_dir, |el| {
                                        el.cursor_pointer()
                                            .hover(move |s| s.bg(hover))
                                            .on_click(cx.listener(
                                                move |this, _: &ClickEvent, _, cx| {
                                                    this.toggle_dir(toggle_path.clone(), cx);
                                                },
                                            ))
                                    })
                                    .child(if is_dir {
                                        Icon::default()
                                            .path(chevron)
                                            .w(chevron_size)
                                            .h(chevron_size)
                                            .flex_none()
                                            .text_color(tokens.colors.muted_foreground)
                                            .into_any_element()
                                    } else {
                                        div().w(chevron_size).flex_none().into_any_element()
                                    })
                                    .child(
                                        img(ImageSource::Resource(row.icon.clone()))
                                            .w(icon_size)
                                            .h(icon_size)
                                            .flex_none(),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(tokens.typography.lg.size)
                                            .line_height(tokens.typography.lg.line_height)
                                            .text_color(tokens.colors.foreground)
                                            .child(row.name.clone()),
                                    ),
                            )
                            .when(show_sep, |this| {
                                this.child(
                                    div()
                                        .h(spacing.hairline)
                                        .ml(spacing.xs + indent + chevron_size + icon_size + spacing.sm)
                                        .mr(spacing.xs)
                                        .bg(tokens.colors.border.opacity(0.45)),
                                )
                            })
                    }))
                    .into_any_element()
            }
        };

        div()
            .id("archive-view")
            .size_full()
            .min_h_0()
            .min_w_0()
            .p(spacing.lg)
            .flex()
            .flex_col()
            .gap(spacing.md)
            .text_color(tokens.colors.foreground)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CancelDialogAction, window, cx| {
                this.close(window, cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    if this.extract_input.is_some() {
                        this.extract_input = None;
                        cx.notify();
                    } else {
                        this.close(window, cx);
                    }
                }
            }))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(spacing.sm)
                    .child(
                        Button::new("archive-view-back")
                            .icon(IconName::ArrowLeft)
                            .ghost()
                            .with_size(Size::Medium)
                            .rounded_full()
                            .tooltip("Back")
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.close(window, cx);
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(tokens.typography.xl.size)
                                    .line_height(tokens.typography.xl.line_height)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.title.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(tokens.typography.md.size)
                                    .line_height(tokens.typography.md.line_height)
                                    .text_color(tokens.colors.muted_foreground)
                                    .child(subtitle),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(spacing.sm)
                    .pb(spacing.sm)
                    .border_b(spacing.hairline)
                    .border_color(tokens.colors.border)
                    .child(
                        Button::new("archive-extract-here")
                            .icon(Icon::default().path(gpui_kit_assets::IconName::FolderPlus.path()))
                            .label(if self.extracting {
                                "Extracting…"
                            } else {
                                "Extract here"
                            })
                            .ghost()
                            .rounded_full()
                            .with_size(Size::Medium)
                            .disabled(self.extracting)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.extract_here(cx);
                            })),
                    )
                    .child(
                        Button::new("archive-extract-to")
                            .icon(IconName::Folder)
                            .label("Extract to…")
                            .ghost()
                            .rounded_full()
                            .with_size(Size::Medium)
                            .disabled(self.extracting)
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.open_extract_to(window, cx);
                            })),
                    ),
            )
            .when_some(extract_row, |this, row| this.child(row))
            .child(list_body)
    }
}
