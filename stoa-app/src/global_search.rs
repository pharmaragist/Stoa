//! Lightweight global search panel (Ctrl+Shift+F) embedded in the right sidebar:
//! search by file/folder name or inside file contents, scoped to the current
//! folder or Home (Global). Root (`/`) is never searched.

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div,
    px,
};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{ActiveTheme as _, IconName, h_flex};

use crate::chrome::{
    SidebarPillState, render_panel_header, render_panel_search_field, render_pill_tabs,
};

const MAX_RESULTS: usize = 80;
const MAX_FILE_BYTES: u64 = 512 * 1024;
const MAX_LINES_PER_FILE: usize = 2000;
const DEBOUNCE: Duration = Duration::from_millis(150);
const SKIP_HEAVY_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".cache",
    ".npm",
    ".cargo",
    ".rustup",
    "__pycache__",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchScope {
    #[default]
    ByName,
    InsideFiles,
}

const SCOPE_LABELS: &[&str] = &["By Name", "Inside Files"];

impl SearchScope {
    const ALL: [Self; 2] = [Self::ByName, Self::InsideFiles];
}

#[derive(Clone, Debug)]
struct SearchHit {
    path: PathBuf,
    display_path: SharedString,
    line_label: Option<SharedString>,
    before: SharedString,
    matched: SharedString,
    after: SharedString,
}

type OpenCallback = Rc<dyn Fn(PathBuf, &mut Window, &mut App) + 'static>;
type CloseCallback = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchOptions {
    pub skip_heavy_dirs: bool,
    pub skip_hidden: bool,
}

pub struct GlobalSearchView {
    scope: SearchScope,
    scope_pill: SidebarPillState,
    global: bool,
    options: SearchOptions,
    input: Entity<InputState>,
    focus_handle: FocusHandle,
    current_dir: PathBuf,
    results: Vec<SearchHit>,
    selected: usize,
    scroll_handle: ScrollHandle,
    searching: bool,
    generation: u64,
    search_task: Option<Task<()>>,
    on_open: OpenCallback,
    on_close: CloseCallback,
    _sub: Subscription,
}

impl GlobalSearchView {
    pub fn new(
        current_dir: PathBuf,
        options: SearchOptions,
        window: &mut Window,
        cx: &mut App,
        on_open: impl Fn(PathBuf, &mut Window, &mut App) + 'static,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Entity<Self> {
        let view = cx.new(|cx| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(SharedString::new_static("Search files or contents…"))
            });
            let _sub = cx.subscribe(&input, |this: &mut Self, _, event: &InputEvent, cx| {
                match event {
                    InputEvent::Change => this.schedule_search(false, cx),
                    InputEvent::PressEnter { .. } => this.schedule_search(true, cx),
                    _ => {}
                }
            });
            Self {
                scope: SearchScope::ByName,
                scope_pill: SidebarPillState::new(0),
                global: false,
                options,
                input,
                focus_handle: cx.focus_handle(),
                current_dir,
                results: Vec::new(),
                selected: 0,
                scroll_handle: ScrollHandle::new(),
                searching: false,
                generation: 0,
                search_task: None,
                on_open: Rc::new(on_open),
                on_close: Rc::new(on_close),
                _sub,
            }
        });
        let input = view.read(cx).input.clone();
        input.update(cx, |state, cx| state.focus(window, cx));
        view
    }

    fn set_scope(&mut self, scope: SearchScope, cx: &mut Context<Self>) {
        if self.scope != scope {
            self.scope = scope;
            self.schedule_search(true, cx);
        }
    }

    fn set_global(&mut self, global: bool, cx: &mut Context<Self>) {
        if self.global != global {
            self.global = global;
            self.schedule_search(true, cx);
        }
    }

    fn schedule_search(&mut self, immediate: bool, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.search_task = None;
        let query = self.input.read(cx).value().trim().to_owned();
        if query.len() < 2 {
            self.results.clear();
            self.searching = false;
            cx.notify();
            return;
        }
        let scope = self.scope;
        let global = self.global;
        let options = self.options;
        let current_dir = self.current_dir.clone();
        self.searching = true;
        cx.notify();
        self.search_task = Some(cx.spawn(async move |this, cx| {
            if !immediate {
                cx.background_executor().timer(DEBOUNCE).await;
            }
            let hits = cx
                .background_executor()
                .spawn(async move { run_search(scope, global, options, &current_dir, &query) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.searching = false;
                this.results = hits;
                this.selected = 0;
                this.scroll_handle.scroll_to_item(0);
                cx.notify();
            });
        }));
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.results.len();
        if len == 0 {
            return;
        }
        let next = (self.selected as isize + delta).clamp(0, len as isize - 1) as usize;
        if next != self.selected {
            self.selected = next;
            self.scroll_handle.scroll_to_item(next);
            cx.notify();
        }
    }

    fn open_selected(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(hit) = self.results.get(self.selected) {
            self.open_hit(hit.path.clone(), window, cx);
        }
    }

    fn open_hit(&self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let on_open = self.on_open.clone();
        on_open(path, window, cx);
    }

    fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        let on_close = self.on_close.clone();
        on_close(window, cx);
    }
}

impl Focusable for GlobalSearchView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for GlobalSearchView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = crate::theme::semantic_tokens(cx);
        let spacing = &tokens.spacing;
        let reduced = cx.theme().motion_tokens().duration_normal.is_zero();
        let weak = cx.entity().downgrade();
        let hover = tokens.colors.muted.alpha(0.5);

        let scope_bar = render_pill_tabs(
            "global-search-scope",
            SCOPE_LABELS,
            &self.scope_pill,
            &tokens,
            reduced,
            move |idx, _, _, cx| {
                if let Some(view) = weak.upgrade() {
                    view.update(cx, |this, cx| {
                        this.scope_pill.select(idx);
                        this.set_scope(SearchScope::ALL[idx], cx);
                    });
                }
            },
        );

        let global = self.global;
        let scope_caption: SharedString = if global || self.current_dir == Path::new("/") {
            SharedString::new_static("Home")
        } else {
            self.current_dir
                .file_name()
                .map(|n| SharedString::from(n.to_string_lossy().into_owned()))
                .unwrap_or_else(|| SharedString::new_static("Current folder"))
        };
        let weak_global = cx.entity().downgrade();
        let options_row = h_flex()
            .mx(spacing.md)
            .px(spacing.md)
            .items_center()
            .justify_between()
            .gap(spacing.sm)
            .child(
                Checkbox::new("global-search-global")
                    .checked(global)
                    .label("Global")
                    .on_click(move |checked, _, cx| {
                        if let Some(view) = weak_global.upgrade() {
                            let checked = *checked;
                            view.update(cx, |this, cx| {
                                this.set_global(checked, cx);
                            });
                        }
                    }),
            )
            .child(
                div()
                    .truncate()
                    .text_size(tokens.typography.xs.size)
                    .text_color(tokens.colors.muted_foreground)
                    .child(scope_caption),
            );

        let body: gpui::AnyElement = if self.searching {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .text_size(tokens.typography.sm.size)
                .text_color(tokens.colors.muted_foreground)
                .child("Searching…")
                .into_any_element()
        } else if self.results.is_empty() {
            crate::chrome::placeholder(
                &tokens,
                gpui_kit_assets::IconName::Search,
                "Global Search",
                "Type at least 2 characters to search.",
            )
            .into_any_element()
        } else {
            let selected = self.selected;
            let active_bg = tokens.colors.selection;
            div()
                .id("global-search-results")
                .flex_1()
                .min_h_0()
                .pb(spacing.xl)
                .overflow_y_scroll()
                .track_scroll(&self.scroll_handle)
                .flex()
                .flex_col()
                .gap(spacing.xs)
                .children(self.results.iter().enumerate().map(|(i, hit)| {
                    let path = hit.path.clone();
                    let is_selected = i == selected;
                    let has_snippet = !hit.matched.is_empty();
                    h_flex()
                        .id(("gs-hit", i))
                        .mx(spacing.md)
                        .px(spacing.lg)
                        .py(spacing.md)
                        .items_center()
                        .gap(spacing.md)
                        .rounded(if has_snippet {
                            tokens.radius.lg
                        } else {
                            tokens.radius.full
                        })
                        .cursor_pointer()
                        .when(is_selected, |el| el.bg(active_bg))
                        .when(!is_selected, |el| el.hover(move |s| s.bg(hover)))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.open_hit(path.clone(), window, cx);
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(spacing.xxs)
                                .child(
                                    h_flex()
                                        .w_full()
                                        .gap(spacing.xs)
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(tokens.typography.md.size)
                                                .line_height(tokens.typography.md.line_height)
                                                .font_weight(tokens.typography.md.weight)
                                                .text_color(tokens.colors.foreground)
                                                .child(hit.display_path.clone()),
                                        )
                                        .when_some(hit.line_label.clone(), |el, line| {
                                            el.child(
                                                div()
                                                    .flex_none()
                                                    .text_size(tokens.typography.sm.size)
                                                    .line_height(tokens.typography.sm.line_height)
                                                    .text_color(tokens.colors.muted_foreground)
                                                    .child(line),
                                            )
                                        }),
                                )
                                .when(has_snippet, |col| {
                                    col.child(
                                        h_flex()
                                            .w_full()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_size(tokens.typography.sm.size)
                                            .line_height(tokens.typography.sm.line_height)
                                            .font_family(tokens.typography.mono.clone())
                                            .child(
                                                div()
                                                    .text_color(tokens.colors.muted_foreground)
                                                    .child(hit.before.clone()),
                                            )
                                            .child(
                                                div()
                                                    .px(px(2.))
                                                    .rounded(tokens.radius.sm)
                                                    .bg(tokens.colors.primary.alpha(0.25))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(tokens.colors.foreground)
                                                    .child(hit.matched.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_color(tokens.colors.muted_foreground)
                                                    .child(hit.after.clone()),
                                            ),
                                    )
                                }),
                        )
                }))
                .into_any_element()
        };

        div()
            .id("global-search-panel")
            .size_full()
            .min_h_0()
            .min_w_0()
            .pt(spacing.md)
            .flex()
            .flex_col()
            .gap(spacing.md)
            .bg(tokens.colors.surface)
            .text_color(tokens.colors.foreground)
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "down" => {
                        cx.stop_propagation();
                        this.move_selection(1, cx);
                    }
                    "up" => {
                        cx.stop_propagation();
                        this.move_selection(-1, cx);
                    }
                    "enter" if !this.results.is_empty() => {
                        cx.stop_propagation();
                        this.open_selected(window, cx);
                    }
                    "escape" => {
                        cx.stop_propagation();
                        this.close(window, cx);
                    }
                    _ => {}
                }
            }))
            .child(render_panel_header(
                "gs-back",
                SharedString::new_static("Search"),
                None,
                &tokens,
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.close(window, cx);
                }),
            ))
            .child(render_panel_search_field(
                &self.input,
                Some(IconName::Search),
                &tokens,
            ))
            .child(scope_bar)
            .child(options_row)
            .child(body)
    }
}

fn contains_ascii_ci(haystack: &[u8], needle_lower: &[u8]) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.len() < needle_lower.len() {
        return false;
    }
    haystack
        .windows(needle_lower.len())
        .any(|w| w.eq_ignore_ascii_case(needle_lower))
}

fn split_highlight(text: &str, needle_lower: &str) -> Option<(String, String, String)> {
    // Fast byte scan avoids allocating `to_lowercase()` on non-matching names/lines.
    if text.is_ascii() && needle_lower.is_ascii() && !contains_ascii_ci(text.as_bytes(), needle_lower.as_bytes()) {
        return None;
    }
    let lower = text.to_lowercase();
    let start = lower.find(needle_lower)?;
    let end = (start + needle_lower.len()).min(text.len());
    if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return None;
    }
    Some((
        text[..start].to_owned(),
        text[start..end].to_owned(),
        text[end..].to_owned(),
    ))
}

fn is_probably_binary(file: &mut File) -> bool {
    let mut buf = [0u8; 512];
    let Ok(n) = file.read(&mut buf) else {
        return true;
    };
    buf[..n].contains(&0)
}

fn search_root(global: bool, current_dir: &Path) -> Option<PathBuf> {
    if global || current_dir == Path::new("/") {
        dirs::home_dir()
    } else {
        Some(current_dir.to_path_buf())
    }
}

fn run_search(
    scope: SearchScope,
    global: bool,
    options: SearchOptions,
    current_dir: &Path,
    query: &str,
) -> Vec<SearchHit> {
    let Some(root) = search_root(global, current_dir) else {
        return Vec::new();
    };
    let needle = query.to_lowercase();
    let mut hits = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        if hits.len() >= MAX_RESULTS {
            break;
        }
        let Ok(read) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.flatten() {
            if hits.len() >= MAX_RESULTS {
                break;
            }
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if ft.is_dir() {
                if options.skip_hidden && name.starts_with('.') {
                    continue;
                }
                if options.skip_heavy_dirs && SKIP_HEAVY_DIRS.contains(&name.as_str()) {
                    continue;
                }
                if scope == SearchScope::ByName
                    && let Some((b, m, a)) = split_highlight(&name, &needle)
                {
                    let display = path
                        .strip_prefix(&root)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .into_owned();
                    hits.push(SearchHit {
                        display_path: SharedString::from(display),
                        path: path.clone(),
                        line_label: None,
                        before: SharedString::from(b),
                        matched: SharedString::from(m),
                        after: SharedString::from(a),
                    });
                }
                stack.push(path);
                continue;
            }
            if scope == SearchScope::ByName {
                if let Some((b, m, a)) = split_highlight(&name, &needle) {
                    let display = path
                        .strip_prefix(&root)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .into_owned();
                    hits.push(SearchHit {
                        display_path: SharedString::from(display),
                        path,
                        line_label: None,
                        before: SharedString::from(b),
                        matched: SharedString::from(m),
                        after: SharedString::from(a),
                    });
                }
                continue;
            }
            if entry.metadata().is_ok_and(|m| m.len() > MAX_FILE_BYTES) {
                continue;
            }
            let Ok(mut file) = File::open(&path) else {
                continue;
            };
            if is_probably_binary(&mut file) {
                continue;
            }
            use std::io::Seek;
            if file.seek(std::io::SeekFrom::Start(0)).is_err() {
                continue;
            }
            let display = path
                .strip_prefix(&root)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned();
            let reader = BufReader::new(file);
            for (idx, line) in reader.lines().take(MAX_LINES_PER_FILE).enumerate() {
                let Ok(line) = line else {
                    break;
                };
                if let Some((b, m, a)) = split_highlight(line.trim(), &needle) {
                    hits.push(SearchHit {
                        display_path: SharedString::from(display.clone()),
                        path: path.clone(),
                        line_label: Some(SharedString::from(format!(":{}", idx + 1))),
                        before: SharedString::from(b),
                        matched: SharedString::from(m),
                        after: SharedString::from(a),
                    });
                    break;
                }
            }
        }
    }
    hits
}
