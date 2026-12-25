//! Embedded M3 Expressive File Tools panel rendered inside the preview sidebar:
//! - Batch Rename (Find & Replace, Case transform, Sequential numbering, live diff)
//! - Duplicate File Finder (Size-first + BLAKE3 hash scan, safe Trash cleanup)
//! - Auto-Organize Folder (Categorizes files into Images/Videos/Audio/Documents/Archives/Code/Installers)

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_component::Disableable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Icon, Sizable as _, Size};
use gpui_kit_assets::IconName as AssetIcon;

use crate::chrome::{SidebarPillState, placeholder, render_panel_header, render_pill_tabs};
use crate::display::format_size;
use crate::settings_view::m3_group_radii;

const TOOL_TAB_LABELS: &[&str] = &["Rename", "Duplicates", "Organize"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolTab {
    BatchRename,
    Duplicates,
    AutoOrganize,
}

impl ToolTab {
    fn index(self) -> usize {
        match self {
            Self::BatchRename => 0,
            Self::Duplicates => 1,
            Self::AutoOrganize => 2,
        }
    }

    fn from_index(ix: usize) -> Self {
        match ix {
            0 => Self::BatchRename,
            1 => Self::Duplicates,
            _ => Self::AutoOrganize,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CaseMode {
    #[default]
    Keep,
    Lower,
    Upper,
    Title,
}

impl CaseMode {
    const ALL: [Self; 4] = [Self::Keep, Self::Lower, Self::Upper, Self::Title];

    fn label(self) -> &'static str {
        match self {
            Self::Keep => "Keep",
            Self::Lower => "lower",
            Self::Upper => "UPPER",
            Self::Title => "Title",
        }
    }
}

struct RenamePreviewRow {
    path: PathBuf,
    old_name: SharedString,
    new_name: SharedString,
    changed: bool,
}

#[derive(Clone)]
struct DuplicateGroup {
    size: u64,
    keep: PathBuf,
    extras: Vec<PathBuf>,
}

struct OrganizeBucket {
    folder: &'static str,
    files: Vec<PathBuf>,
}

pub struct ToolsView {
    tab: ToolTab,
    tab_pill: SidebarPillState,
    current_dir: PathBuf,
    // Batch Rename state
    rename_sources: Vec<PathBuf>,
    find_input: Entity<InputState>,
    replace_input: Entity<InputState>,
    find_text: SharedString,
    replace_text: SharedString,
    case_mode: CaseMode,
    add_counter: bool,
    rename_rows: Vec<RenamePreviewRow>,
    // Duplicates state
    dup_scanning: bool,
    dup_groups: Vec<DuplicateGroup>,
    dup_recoverable_bytes: u64,
    // Auto-Organize state
    org_buckets: Vec<OrganizeBucket>,
    // Shared status
    busy: bool,
    status_msg: Option<SharedString>,
    on_done: Rc<dyn Fn(&mut App)>,
    on_close: Rc<dyn Fn(&mut App)>,
    focus_handle: FocusHandle,
    _subs: Vec<Subscription>,
}

impl Focusable for ToolsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ToolsView {
    pub fn new(
        initial_tab: ToolTab,
        current_dir: PathBuf,
        selected_paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_done: impl Fn(&mut App) + 'static,
        on_close: impl Fn(&mut App) + 'static,
    ) -> Self {
        let find_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(SharedString::new_static("Find text…"))
        });
        let replace_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(SharedString::new_static("Replace with…"))
        });

        let sub1 = cx.subscribe(&find_input, |this: &mut Self, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let next = input.read(cx).value();
                if next != this.find_text {
                    this.find_text = next;
                    this.rebuild_rename_preview();
                    cx.notify();
                }
            }
        });
        let sub2 = cx.subscribe(
            &replace_input,
            |this: &mut Self, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let next = input.read(cx).value();
                    if next != this.replace_text {
                        this.replace_text = next;
                        this.rebuild_rename_preview();
                        cx.notify();
                    }
                }
            },
        );

        let org_buckets = compute_organize_buckets(&current_dir);

        let mut view = Self {
            tab: initial_tab,
            tab_pill: SidebarPillState::new(initial_tab.index()),
            current_dir,
            rename_sources: selected_paths,
            find_input,
            replace_input,
            find_text: SharedString::default(),
            replace_text: SharedString::default(),
            case_mode: CaseMode::Keep,
            add_counter: false,
            rename_rows: Vec::new(),
            dup_scanning: false,
            dup_groups: Vec::new(),
            dup_recoverable_bytes: 0,
            org_buckets,
            busy: false,
            status_msg: None,
            on_done: Rc::new(on_done),
            on_close: Rc::new(on_close),
            focus_handle: cx.focus_handle(),
            _subs: vec![sub1, sub2],
        };
        view.rebuild_rename_preview();
        if initial_tab == ToolTab::Duplicates {
            view.start_duplicate_scan(cx);
        }
        view
    }

    pub fn focus_panel(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            let on_close = self.on_close.clone();
            on_close(cx);
            cx.stop_propagation();
        }
    }

    fn select_tab(&mut self, tab: ToolTab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.tab_pill.select(tab.index());
        self.status_msg = None;
        if tab == ToolTab::Duplicates && self.dup_groups.is_empty() && !self.dup_scanning {
            self.start_duplicate_scan(cx);
        }
        cx.notify();
    }

    fn rebuild_rename_preview(&mut self) {
        let find = self.find_text.as_ref();
        let replace = self.replace_text.as_ref();
        self.rename_rows = self
            .rename_sources
            .iter()
            .enumerate()
            .map(|(ix, path)| {
                let old = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let (stem, ext) = split_stem_ext(&old);
                let mut next_stem = if !find.is_empty() {
                    stem.replace(find, replace)
                } else {
                    stem.to_string()
                };
                next_stem = match self.case_mode {
                    CaseMode::Keep => next_stem,
                    CaseMode::Lower => next_stem.to_lowercase(),
                    CaseMode::Upper => next_stem.to_uppercase(),
                    CaseMode::Title => to_title_case(&next_stem),
                };
                if self.add_counter {
                    next_stem = format!("{:03}_{}", ix + 1, next_stem);
                }
                let next_name = match ext {
                    Some(e) => format!("{next_stem}.{e}"),
                    None => next_stem,
                };
                let changed = next_name != old;
                RenamePreviewRow {
                    path: path.clone(),
                    old_name: SharedString::from(old),
                    new_name: SharedString::from(next_name),
                    changed,
                }
            })
            .collect();
    }

    fn apply_batch_rename(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let pairs: Vec<(PathBuf, PathBuf)> = self
            .rename_rows
            .iter()
            .filter(|r| r.changed)
            .filter_map(|r| {
                let parent = r.path.parent()?;
                Some((r.path.clone(), parent.join(r.new_name.as_ref())))
            })
            .collect();
        if pairs.is_empty() {
            return;
        }
        self.busy = true;
        self.status_msg = Some(SharedString::new_static("Renaming…"));
        let on_done = self.on_done.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut count = 0usize;
                    for (from, to) in pairs {
                        if !to.exists() {
                            fs::rename(&from, &to)
                                .map_err(|e| format!("Rename failed: {e}"))?;
                            count += 1;
                        }
                    }
                    Ok::<usize, String>(count)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                match result {
                    Ok(n) => {
                        view.status_msg = Some(SharedString::from(format!("Renamed {n} items")));
                    }
                    Err(err) => {
                        view.status_msg = Some(SharedString::from(err));
                    }
                }
                cx.notify();
            });
            let _ = cx.update(|cx| on_done(cx));
        })
        .detach();
    }

    fn start_duplicate_scan(&mut self, cx: &mut Context<Self>) {
        if self.dup_scanning {
            return;
        }
        let dir = self.current_dir.clone();
        self.dup_scanning = true;
        self.dup_groups.clear();
        self.dup_recoverable_bytes = 0;
        self.status_msg = Some(SharedString::new_static("Scanning for duplicates…"));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let groups = cx
                .background_executor()
                .spawn(async move { scan_duplicates(&dir) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.dup_scanning = false;
                view.dup_recoverable_bytes = groups
                    .iter()
                    .map(|g| g.size * g.extras.len() as u64)
                    .sum();
                view.dup_groups = groups;
                view.status_msg = None;
                cx.notify();
            });
        })
        .detach();
    }

    fn trash_duplicates(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.dup_groups.is_empty() {
            return;
        }
        let to_trash: Vec<PathBuf> = self
            .dup_groups
            .iter()
            .flat_map(|g| g.extras.iter().cloned())
            .collect();
        self.busy = true;
        self.status_msg = Some(SharedString::new_static("Moving duplicates to Trash…"));
        let on_done = self.on_done.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let count = to_trash.len();
            let result = cx
                .background_executor()
                .spawn(async move {
                    trash::delete_all(&to_trash).map_err(|e| format!("Trash failed: {e}"))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                match result {
                    Ok(()) => {
                        view.dup_groups.clear();
                        view.dup_recoverable_bytes = 0;
                        view.status_msg =
                            Some(SharedString::from(format!("Trashed {count} duplicate files")));
                    }
                    Err(err) => {
                        view.status_msg = Some(SharedString::from(err));
                    }
                }
                cx.notify();
            });
            let _ = cx.update(|cx| on_done(cx));
        })
        .detach();
    }

    fn apply_auto_organize(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.org_buckets.is_empty() {
            return;
        }
        let dir = self.current_dir.clone();
        let moves: Vec<(&'static str, Vec<PathBuf>)> = self
            .org_buckets
            .iter()
            .map(|b| (b.folder, b.files.clone()))
            .collect();
        self.busy = true;
        self.status_msg = Some(SharedString::new_static("Organizing folder…"));
        let on_done = self.on_done.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut moved = 0usize;
                    for (folder, files) in moves {
                        let target_dir = dir.join(folder);
                        fs::create_dir_all(&target_dir)
                            .map_err(|e| format!("Create {folder} failed: {e}"))?;
                        for src in files {
                            let Some(name) = src.file_name() else {
                                continue;
                            };
                            let dst = target_dir.join(name);
                            if !dst.exists() {
                                fs::rename(&src, &dst)
                                    .map_err(|e| format!("Move failed: {e}"))?;
                                moved += 1;
                            }
                        }
                    }
                    Ok::<usize, String>(moved)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                match result {
                    Ok(n) => {
                        view.org_buckets = compute_organize_buckets(&view.current_dir);
                        view.status_msg =
                            Some(SharedString::from(format!("Organized {n} files")));
                    }
                    Err(err) => {
                        view.status_msg = Some(SharedString::from(err));
                    }
                }
                cx.notify();
            });
            let _ = cx.update(|cx| on_done(cx));
        })
        .detach();
    }
}

impl Render for ToolsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let roles = crate::theme::color_roles(cx);
        let tokens = crate::theme::semantic_tokens(cx);
        let weak = cx.entity().downgrade();
        let on_close = self.on_close.clone();

        let header = render_panel_header(
            "tools-close",
            SharedString::new_static("File Tools"),
            None,
            &tokens,
            move |_: &ClickEvent, _window, cx| on_close(cx),
        );

        let weak_tab = weak.clone();
        let reduced = false;
        let tabs = div().px(tokens.spacing.lg).pb(tokens.spacing.sm).child(
            render_pill_tabs(
                "tools-tabs",
                TOOL_TAB_LABELS,
                &self.tab_pill,
                &tokens,
                reduced,
                move |ix, _event, _window, cx| {
                    let _ = weak_tab.update(cx, |view, cx| {
                        view.select_tab(ToolTab::from_index(ix), cx);
                    });
                },
            ),
        );

        let body = match self.tab {
            ToolTab::BatchRename => {
                let changed_count = self.rename_rows.iter().filter(|r| r.changed).count();
                let weak_case = weak.clone();
                let weak_cnt = weak.clone();
                let weak_apply = weak.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap(tokens.spacing.md)
                    .child(Input::new(&self.find_input).cleanable(true))
                    .child(Input::new(&self.replace_input).cleanable(true))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(tokens.spacing.xs)
                            .children(CaseMode::ALL.into_iter().enumerate().map(|(ix, mode)| {
                                let active = self.case_mode == mode;
                                let weak = weak_case.clone();
                                div()
                                    .id(("br-case", ix))
                                    .cursor_pointer()
                                    .px(px(10.))
                                    .py(px(6.))
                                    .rounded_full()
                                    .bg(if active {
                                        roles.primary()
                                    } else {
                                        roles.surface_container_high()
                                    })
                                    .text_color(if active {
                                        roles.on_primary()
                                    } else {
                                        roles.on_surface()
                                    })
                                    .text_size(tokens.typography.xs.size)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .on_click(move |_, _, cx| {
                                        let _ = weak.update(cx, |view, cx| {
                                            view.case_mode = mode;
                                            view.rebuild_rename_preview();
                                            cx.notify();
                                        });
                                    })
                                    .child(mode.label())
                            }))
                            .child({
                                let active = self.add_counter;
                                div()
                                    .id("br-counter")
                                    .cursor_pointer()
                                    .px(px(10.))
                                    .py(px(6.))
                                    .rounded_full()
                                    .bg(if active {
                                        roles.primary()
                                    } else {
                                        roles.surface_container_high()
                                    })
                                    .text_color(if active {
                                        roles.on_primary()
                                    } else {
                                        roles.on_surface()
                                    })
                                    .text_size(tokens.typography.xs.size)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .on_click(move |_, _, cx| {
                                        let _ = weak_cnt.update(cx, |view, cx| {
                                            view.add_counter = !view.add_counter;
                                            view.rebuild_rename_preview();
                                            cx.notify();
                                        });
                                    })
                                    .child("001_ Counter")
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .when(self.rename_rows.is_empty(), |el| {
                                el.child(placeholder(
                                    &tokens,
                                    AssetIcon::Pencil,
                                    "No items selected",
                                    "Select files to batch rename.",
                                ))
                            })
                            .children(self.rename_rows.iter().take(40).enumerate().map(
                                |(ix, row)| {
                                    let count = self.rename_rows.len().min(40);
                                    let (top_r, bot_r) = m3_group_radii(ix, count);
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .px(tokens.spacing.md)
                                        .py(px(10.))
                                        .rounded_t(top_r)
                                        .rounded_b(bot_r)
                                        .bg(roles.surface_container_high())
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(tokens.typography.xs.size)
                                                .text_color(roles.on_surface_variant())
                                                .child(row.old_name.clone()),
                                        )
                                        .when(row.changed, |el| {
                                            el.child(
                                                div()
                                                    .truncate()
                                                    .text_size(tokens.typography.sm.size)
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(roles.primary())
                                                    .child(format!("→ {}", row.new_name)),
                                            )
                                        })
                                },
                            )),
                    )
                    .child(
                        Button::new("br-apply")
                            .primary()
                            .with_size(Size::Small)
                            .disabled(self.busy || changed_count == 0)
                            .label(format!("Rename {changed_count} items"))
                            .on_click(move |_, _, cx| {
                                let _ = weak_apply.update(cx, |view, cx| {
                                    view.apply_batch_rename(cx);
                                });
                            }),
                    )
                    .into_any_element()
            }
            ToolTab::Duplicates => {
                let weak_scan = weak.clone();
                let weak_trash = weak.clone();
                let extra_count: usize = self.dup_groups.iter().map(|g| g.extras.len()).sum();
                div()
                    .flex()
                    .flex_col()
                    .gap(tokens.spacing.md)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(tokens.typography.xs.size)
                                    .text_color(roles.on_surface_variant())
                                    .child(if self.dup_scanning {
                                        SharedString::new_static("Scanning with BLAKE3…")
                                    } else if self.dup_groups.is_empty() {
                                        SharedString::new_static("No duplicates found")
                                    } else {
                                        SharedString::from(format!(
                                            "{extra_count} duplicates ({} recoverable)",
                                            format_size(self.dup_recoverable_bytes)
                                        ))
                                    }),
                            )
                            .child(
                                Button::new("dup-rescan")
                                    .ghost()
                                    .with_size(Size::XSmall)
                                    .disabled(self.dup_scanning)
                                    .label("Rescan")
                                    .on_click(move |_, _, cx| {
                                        let _ = weak_scan.update(cx, |view, cx| {
                                            view.start_duplicate_scan(cx);
                                        });
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .when(!self.dup_scanning && self.dup_groups.is_empty(), |el| {
                                el.child(placeholder(
                                    &tokens,
                                    AssetIcon::Copy,
                                    "No duplicate files",
                                    "Every file in this folder is unique.",
                                ))
                            })
                            .children(self.dup_groups.iter().take(30).enumerate().map(
                                |(ix, grp)| {
                                    let count = self.dup_groups.len().min(30);
                                    let (top_r, bot_r) = m3_group_radii(ix, count);
                                    let keep_name = grp
                                        .keep
                                        .file_name()
                                        .map(|n| n.to_string_lossy().into_owned())
                                        .unwrap_or_default();
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(tokens.spacing.sm)
                                        .px(tokens.spacing.md)
                                        .py(px(12.))
                                        .rounded_t(top_r)
                                        .rounded_b(bot_r)
                                        .bg(roles.surface_container_high())
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w(px(0.))
                                                .truncate()
                                                .text_size(tokens.typography.sm.size)
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(roles.on_surface())
                                                .child(keep_name),
                                        )
                                        .child(
                                            div()
                                                .text_size(tokens.typography.xs.size)
                                                .text_color(roles.on_surface_variant())
                                                .child(format!(
                                                    "+{} ({})",
                                                    grp.extras.len(),
                                                    format_size(grp.size)
                                                )),
                                        )
                                },
                            )),
                    )
                    .when(extra_count > 0, |el| {
                        el.child(
                            Button::new("dup-trash")
                                .danger()
                                .with_size(Size::Small)
                                .disabled(self.busy)
                                .label(format!("Trash {extra_count} Duplicates"))
                                .on_click(move |_, _, cx| {
                                    let _ = weak_trash.update(cx, |view, cx| {
                                        view.trash_duplicates(cx);
                                    });
                                }),
                        )
                    })
                    .into_any_element()
            }
            ToolTab::AutoOrganize => {
                let total_files: usize = self.org_buckets.iter().map(|b| b.files.len()).sum();
                let weak_org = weak.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap(tokens.spacing.md)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .when(self.org_buckets.is_empty(), |el| {
                                el.child(placeholder(
                                    &tokens,
                                    AssetIcon::Folder,
                                    "Already organized",
                                    "No loose categorizable files in this folder.",
                                ))
                            })
                            .children(self.org_buckets.iter().enumerate().map(|(ix, bucket)| {
                                let (top_r, bot_r) = m3_group_radii(ix, self.org_buckets.len());
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .px(tokens.spacing.md)
                                    .py(px(14.))
                                    .rounded_t(top_r)
                                    .rounded_b(bot_r)
                                    .bg(roles.surface_container_high())
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(tokens.spacing.sm)
                                            .child(
                                                Icon::new(AssetIcon::Folder)
                                                    .size(px(16.))
                                                    .text_color(roles.primary()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(tokens.typography.sm.size)
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(roles.on_surface())
                                                    .child(bucket.folder),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(tokens.typography.xs.size)
                                            .text_color(roles.on_surface_variant())
                                            .child(format!("{} files", bucket.files.len())),
                                    )
                            })),
                    )
                    .when(total_files > 0, |el| {
                        el.child(
                            Button::new("org-apply")
                                .primary()
                                .with_size(Size::Small)
                                .disabled(self.busy)
                                .label(format!("Organize {total_files} Files"))
                                .on_click(move |_, _, cx| {
                                    let _ = weak_org.update(cx, |view, cx| {
                                        view.apply_auto_organize(cx);
                                    });
                                }),
                        )
                    })
                    .into_any_element()
            }
        };

        div()
            .id("tools-view")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .flex()
            .flex_col()
            .min_h(px(0.))
            .child(header)
            .child(tabs)
            .child(
                div()
                    .id("tools-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .px(tokens.spacing.lg)
                    .py(tokens.spacing.md)
                    .flex()
                    .flex_col()
                    .gap(tokens.spacing.md)
                    .child(body)
                    .when_some(self.status_msg.clone(), |col, msg| {
                        col.child(
                            div()
                                .text_size(tokens.typography.xs.size)
                                .text_color(roles.on_surface_variant())
                                .child(msg),
                        )
                    }),
            )
    }
}

fn split_stem_ext(name: &str) -> (&str, Option<&str>) {
    match name.rfind('.') {
        Some(pos) if pos > 0 => (&name[..pos], Some(&name[pos + 1..])),
        _ => (name, None),
    }
}

fn to_title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut cap_next = true;
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            if cap_next {
                for up in ch.to_uppercase() {
                    out.push(up);
                }
                cap_next = false;
            } else {
                for lo in ch.to_lowercase() {
                    out.push(lo);
                }
            }
        } else {
            out.push(ch);
            cap_next = true;
        }
    }
    out
}

fn scan_duplicates(root: &Path) -> Vec<DuplicateGroup> {
    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    collect_files_by_size(root, &mut by_size, 0);

    let mut groups = Vec::new();
    for (size, paths) in by_size {
        if size == 0 || paths.len() < 2 {
            continue;
        }
        let mut by_hash: HashMap<[u8; 32], Vec<PathBuf>> = HashMap::new();
        for path in paths {
            if let Ok(hash) = hash_file_blake3(&path) {
                by_hash.entry(hash).or_default().push(path);
            }
        }
        for (_, mut dupes) in by_hash {
            if dupes.len() < 2 {
                continue;
            }
            dupes.sort();
            let keep = dupes.remove(0);
            groups.push(DuplicateGroup {
                size,
                keep,
                extras: dupes,
            });
        }
    }
    groups.sort_by(|a, b| (b.size * b.extras.len() as u64).cmp(&(a.size * a.extras.len() as u64)));
    groups
}

fn collect_files_by_size(dir: &Path, map: &mut HashMap<u64, Vec<PathBuf>>, depth: usize) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_files_by_size(&entry.path(), map, depth + 1);
        } else if meta.is_file() {
            map.entry(meta.len()).or_default().push(entry.path());
        }
    }
}

fn hash_file_blake3(path: &Path) -> std::io::Result<[u8; 32]> {
    let file = File::open(path)?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(*hasher.finalize().as_bytes())
}

fn compute_organize_buckets(dir: &Path) -> Vec<OrganizeBucket> {
    let mut map: HashMap<&'static str, Vec<PathBuf>> = HashMap::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let path = entry.path();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        let folder = match ext.as_str() {
            "png" | "jpg" | "jpeg" | "webp" | "avif" | "gif" | "bmp" | "svg" | "ico" | "heic" => {
                "Images"
            }
            "mp4" | "mkv" | "webm" | "mov" | "avi" | "flv" | "m4v" => "Videos",
            "mp3" | "wav" | "flac" | "ogg" | "opus" | "aac" | "m4a" => "Audio",
            "pdf" | "doc" | "docx" | "odt" | "rtf" | "txt" | "md" | "epub" | "xlsx" | "pptx"
            | "csv" => "Documents",
            "zip" | "7z" | "tar" | "gz" | "zst" | "xz" | "bz2" | "rar" => "Archives",
            "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "c" | "cpp" | "h" | "go" | "java"
            | "sh" | "toml" | "json" | "yaml" | "yml" | "html" | "css" => "Code",
            "deb" | "rpm" | "appimage" | "flatpak" | "pkg" | "iso" | "exe" | "msi" => "Installers",
            _ => continue,
        };
        map.entry(folder).or_default().push(path);
    }
    let mut buckets: Vec<OrganizeBucket> = map
        .into_iter()
        .map(|(folder, files)| OrganizeBucket { folder, files })
        .collect();
    buckets.sort_by(|a, b| a.folder.cmp(b.folder));
    buckets
}
