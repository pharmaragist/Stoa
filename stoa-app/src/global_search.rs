//! Lightweight global search panel (Ctrl+Shift+F) embedded in the right sidebar:
//! search file names across Home, Home & Root, or search inside files (IDE-style).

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
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::tab::{Tab, TabBar};
use gpui_component::{Icon, IconName, Sizable as _, Size, h_flex};

const MAX_RESULTS: usize = 80;
const MAX_FILE_BYTES: u64 = 512 * 1024;
const MAX_LINES_PER_FILE: usize = 2000;
const DEBOUNCE: Duration = Duration::from_millis(150);
const SKIP_ROOT_DIRS: &[&str] = &["proc", "sys", "dev", "run", "tmp"];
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
    Home,
    HomeAndRoot,
    InsideFiles,
}

impl SearchScope {
    const ALL: [Self; 3] = [Self::Home, Self::HomeAndRoot, Self::InsideFiles];

    fn label(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::HomeAndRoot => "Home & Root",
            Self::InsideFiles => "Inside Files",
        }
    }
}

#[derive(Clone, Debug)]
struct SearchHit {
    path: PathBuf,
    display_path: SharedString,
    line_no: Option<usize>,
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
                scope: SearchScope::Home,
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
                .spawn(async move { run_search(scope, options, &current_dir, &query) })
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
        let scope_index = SearchScope::ALL
            .iter()
            .position(|s| *s == self.scope)
            .unwrap_or(0);
        let weak = cx.entity().downgrade();
        let hover = tokens.colors.muted.alpha(0.55);

        let scope_bar = TabBar::new("global-search-scope")
            .underline()
            .w_full()
            .selected_index(scope_index)
            .on_click(move |idx, _, cx| {
                if let Some(view) = weak.upgrade() {
                    view.update(cx, |this, cx| {
                        this.set_scope(SearchScope::ALL[*idx], cx);
                    });
                }
            })
            .children(
                SearchScope::ALL
                    .iter()
                    .map(|s| Tab::new().label(s.label()).flex_1()),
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
            let count = self.results.len();
            let selected = self.selected;
            let active_bg = tokens.colors.selection;
            div()
                .id("global-search-results")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll_handle)
                .flex()
                .flex_col()
                .children(self.results.iter().enumerate().map(|(i, hit)| {
                    let path = hit.path.clone();
                    let show_sep = i + 1 < count;
                    let is_selected = i == selected;
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .child(
                            h_flex()
                                .id(("gs-hit", i))
                                .w_full()
                                .items_center()
                                .gap(spacing.sm)
                                .px(spacing.sm)
                                .py(spacing.sm)
                                .rounded(tokens.radius.sm)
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
                                                        .text_color(tokens.colors.foreground)
                                                        .child(hit.display_path.clone()),
                                                )
                                                .when_some(hit.line_no, |el, line| {
                                                    el.child(
                                                        div()
                                                            .flex_none()
                                                            .text_size(tokens.typography.sm.size)
                                                            .line_height(tokens.typography.sm.line_height)
                                                            .text_color(
                                                                tokens.colors.muted_foreground,
                                                            )
                                                            .child(format!(":{line}")),
                                                    )
                                                }),
                                        )
                                        .when(!hit.matched.is_empty(), |col| {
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
                                                            .text_color(
                                                                tokens.colors.muted_foreground,
                                                            )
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
                                                            .text_color(
                                                                tokens.colors.muted_foreground,
                                                            )
                                                            .child(hit.after.clone()),
                                                    ),
                                            )
                                        }),
                                ),
                        )
                        .when(show_sep, |el| {
                            el.child(
                                div()
                                    .h(spacing.hairline)
                                    .mx(spacing.xs)
                                    .bg(tokens.colors.border.opacity(0.45)),
                            )
                        })
                }))
                .into_any_element()
        };

        div()
            .id("global-search-panel")
            .size_full()
            .min_h_0()
            .min_w_0()
            .p(spacing.lg)
            .flex()
            .flex_col()
            .gap(spacing.md)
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
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(spacing.sm)
                    .child(
                        Button::new("gs-back")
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
                            .truncate()
                            .text_size(tokens.typography.xl.size)
                            .line_height(tokens.typography.xl.line_height)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Search"),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(spacing.xs)
                    .pb(spacing.xs)
                    .border_b(spacing.hairline)
                    .border_color(tokens.colors.border)
                    .child(
                        Icon::new(IconName::Search)
                            .with_size(Size::Large)
                            .flex_none()
                            .text_color(tokens.colors.primary),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.input)
                                .appearance(false)
                                .bordered(false)
                                .focus_bordered(false)
                                .with_size(Size::Large)
                                .px_0()
                                .w_full(),
                        ),
                    ),
            )
            .child(scope_bar)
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

fn run_search(
    scope: SearchScope,
    options: SearchOptions,
    current_dir: &Path,
    query: &str,
) -> Vec<SearchHit> {
    let needle = query.to_lowercase();
    let mut hits = Vec::new();
    let roots: Vec<PathBuf> = match scope {
        SearchScope::Home => dirs::home_dir().into_iter().collect(),
        SearchScope::HomeAndRoot => vec![PathBuf::from("/")],
        SearchScope::InsideFiles => vec![current_dir.to_path_buf()],
    };
    let mut stack = roots;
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
                if scope == SearchScope::HomeAndRoot
                    && dir == Path::new("/")
                    && SKIP_ROOT_DIRS.contains(&name.as_str())
                {
                    continue;
                }
                if options.skip_heavy_dirs && SKIP_HEAVY_DIRS.contains(&name.as_str()) {
                    continue;
                }
                if scope != SearchScope::InsideFiles
                    && let Some((b, m, a)) = split_highlight(&name, &needle)
                {
                    hits.push(SearchHit {
                        display_path: SharedString::from(path.to_string_lossy().into_owned()),
                        path: path.clone(),
                        line_no: None,
                        before: SharedString::from(b),
                        matched: SharedString::from(m),
                        after: SharedString::from(a),
                    });
                }
                stack.push(path);
                continue;
            }
            if scope != SearchScope::InsideFiles {
                if let Some((b, m, a)) = split_highlight(&name, &needle) {
                    hits.push(SearchHit {
                        display_path: SharedString::from(path.to_string_lossy().into_owned()),
                        path,
                        line_no: None,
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
            let reader = BufReader::new(file);
            for (idx, line) in reader.lines().take(MAX_LINES_PER_FILE).enumerate() {
                let Ok(line) = line else {
                    break;
                };
                if let Some((b, m, a)) = split_highlight(line.trim(), &needle) {
                    hits.push(SearchHit {
                        display_path: SharedString::from(path.to_string_lossy().into_owned()),
                        path: path.clone(),
                        line_no: Some(idx + 1),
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
