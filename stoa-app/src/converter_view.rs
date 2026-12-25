//! Embedded M3 Expressive Universal File Converter view rendered inside the preview sidebar.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_base::Switch as BaseSwitch;
use gpui_component::Disableable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{Icon, IconName, Sizable as _, Size};
use gpui_kit_assets::IconName as AssetIcon;

use crate::chrome::{placeholder, render_panel_header, render_panel_search_field};
use crate::converter::{
    ConvertOptions, FormatCategory, QualityPreset, TargetFormat, ToolAvailability, common_targets,
    convert_file, detect_source_format,
};
use crate::settings_view::m3_group_radii;

#[derive(Clone, Debug)]
enum JobStatus {
    Pending,
    Converting,
    Done(SharedString),
    Failed(SharedString),
    Cancelled,
}

struct ConvertJob {
    source: PathBuf,
    name: SharedString,
    ext_badge: SharedString,
    status: JobStatus,
}

pub struct ConverterView {
    jobs: Vec<ConvertJob>,
    targets: Vec<TargetFormat>,
    filtered_targets: Vec<usize>,
    selected_target: Option<usize>,
    options: ConvertOptions,
    tools: ToolAvailability,
    search_input: Entity<InputState>,
    query: SharedString,
    running: bool,
    completed_count: usize,
    failed_count: usize,
    cancel_flag: Arc<AtomicBool>,
    summary_label: SharedString,
    on_done: Rc<dyn Fn(&mut App)>,
    on_close: Rc<dyn Fn(&mut App)>,
    focus_handle: FocusHandle,
    _sub: Subscription,
}

impl Focusable for ConverterView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ConverterView {
    pub fn new(
        sources: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_done: impl Fn(&mut App) + 'static,
        on_close: impl Fn(&mut App) + 'static,
    ) -> Self {
        let tools = ToolAvailability::detect();
        let targets = common_targets(&sources, tools);
        let filtered_targets: Vec<usize> = (0..targets.len()).collect();
        let selected_target = if targets.is_empty() { None } else { Some(0) };

        let jobs: Vec<ConvertJob> = sources
            .into_iter()
            .map(|source| {
                let name = source
                    .file_name()
                    .map(|n| SharedString::from(n.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| SharedString::new_static("item"));
                let detected = detect_source_format(&source);
                let ext_badge = if detected.ext.is_empty() {
                    SharedString::new_static("FILE")
                } else {
                    SharedString::from(detected.ext.to_uppercase())
                };
                ConvertJob {
                    source,
                    name,
                    ext_badge,
                    status: JobStatus::Pending,
                }
            })
            .collect();

        let summary_label = if jobs.len() == 1 {
            SharedString::new_static("1 file selected")
        } else {
            SharedString::from(format!("{} files selected", jobs.len()))
        };

        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(SharedString::new_static("Filter target formats…"))
        });
        let _sub = cx.subscribe(&search_input, |this: &mut Self, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let next = input.read(cx).value();
                if next != this.query {
                    this.query = next;
                    this.rebuild_filtered();
                    cx.notify();
                }
            }
        });

        Self {
            jobs,
            targets,
            filtered_targets,
            selected_target,
            options: ConvertOptions::default(),
            tools,
            search_input,
            query: SharedString::default(),
            running: false,
            completed_count: 0,
            failed_count: 0,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            summary_label,
            on_done: Rc::new(on_done),
            on_close: Rc::new(on_close),
            focus_handle: cx.focus_handle(),
            _sub,
        }
    }

    pub fn focus_panel(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
    }

    fn rebuild_filtered(&mut self) {
        let needle = self.query.trim().to_lowercase();
        self.filtered_targets.clear();
        for (idx, target) in self.targets.iter().enumerate() {
            if needle.is_empty()
                || target.label.to_lowercase().contains(&needle)
                || target.extension.to_lowercase().contains(&needle)
                || target.category.label().to_lowercase().contains(&needle)
                || target.engine.to_lowercase().contains(&needle)
            {
                self.filtered_targets.push(idx);
            }
        }
        if let Some(sel) = self.selected_target {
            if !self.filtered_targets.contains(&sel) {
                self.selected_target = self.filtered_targets.first().copied();
            }
        } else {
            self.selected_target = self.filtered_targets.first().copied();
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            if !self.query.is_empty() {
                self.query = SharedString::default();
                self.search_input.update(cx, |input, cx| {
                    input.set_value(SharedString::default(), window, cx);
                });
                self.rebuild_filtered();
                cx.notify();
            } else {
                self.cancel_flag.store(true, Ordering::Relaxed);
                let on_close = self.on_close.clone();
                on_close(cx);
            }
            cx.stop_propagation();
        }
    }

    fn start_conversion(&mut self, cx: &mut Context<Self>) {
        if self.running || self.jobs.is_empty() {
            return;
        }
        let Some(target_idx) = self.selected_target else {
            return;
        };
        let Some(&target) = self.targets.get(target_idx) else {
            return;
        };

        self.running = true;
        self.completed_count = 0;
        self.failed_count = 0;
        for job in &mut self.jobs {
            job.status = JobStatus::Pending;
        }

        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel_flag = cancel.clone();
        let options = self.options;
        let tools = self.tools;
        let paths: Vec<PathBuf> = self.jobs.iter().map(|j| j.source.clone()).collect();
        let on_done = self.on_done.clone();

        cx.notify();

        cx.spawn(async move |this, cx| {
            for (idx, source) in paths.into_iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    let _ = this.update(cx, |view, cx| {
                        for job in view.jobs.iter_mut().skip(idx) {
                            job.status = JobStatus::Cancelled;
                        }
                        view.running = false;
                        cx.notify();
                    });
                    return;
                }

                let _ = this.update(cx, |view, cx| {
                    if let Some(job) = view.jobs.get_mut(idx) {
                        job.status = JobStatus::Converting;
                    }
                    cx.notify();
                });

                let result = cx
                    .background_executor()
                    .spawn(async move { convert_file(&source, target, options, tools) })
                    .await;

                let _ = this.update(cx, |view, cx| {
                    if let Some(job) = view.jobs.get_mut(idx) {
                        match result {
                            Ok(out_path) => {
                                let out_name = out_path
                                    .file_name()
                                    .map(|n| SharedString::from(n.to_string_lossy().into_owned()))
                                    .unwrap_or_else(|| SharedString::new_static("Done"));
                                job.status = JobStatus::Done(out_name);
                                view.completed_count += 1;
                            }
                            Err(err) => {
                                job.status = JobStatus::Failed(SharedString::from(err));
                                view.failed_count += 1;
                            }
                        }
                    }
                    cx.notify();
                });
            }

            let _ = this.update(cx, |view, cx| {
                view.running = false;
                cx.notify();
            });
            let _ = cx.update(|cx| {
                on_done(cx);
            });
        })
        .detach();
    }

    fn cancel_conversion(&mut self, cx: &mut Context<Self>) {
        self.cancel_flag.store(true, Ordering::Relaxed);
        cx.notify();
    }

    fn render_section_pill(
        &self,
        icon: AssetIcon,
        label: &'static str,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let roles = crate::theme::color_roles(cx);
        let tokens = crate::theme::semantic_tokens(cx);
        div()
            .flex()
            .items_center()
            .gap(tokens.spacing.xs)
            .px(tokens.spacing.md)
            .py(tokens.spacing.sm)
            .rounded_full()
            .bg(roles.primary_container())
            .text_color(roles.on_primary_container())
            .text_size(tokens.typography.sm.size)
            .font_weight(FontWeight::SEMIBOLD)
            .child(
                Icon::new(icon)
                    .size(px(14.))
                    .text_color(roles.on_primary_container()),
            )
            .child(label)
    }

    fn render_m3_switch(
        &self,
        id: &'static str,
        checked: bool,
        on_toggle: impl Fn(bool, &mut Window, &mut App) + 'static,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let roles = crate::theme::color_roles(cx);
        let track_bg = if checked {
            roles.primary()
        } else {
            roles.surface_container_highest()
        };
        let track_border = if checked {
            roles.primary()
        } else {
            roles.outline()
        };
        let thumb_bg = if checked {
            roles.on_primary()
        } else {
            roles.outline()
        };
        let thumb_size = if checked { px(24.) } else { px(16.) };
        let thumb_x = if checked { px(22.) } else { px(6.) };
        let icon_color = roles.primary();

        BaseSwitch::new(id)
            .checked(checked)
            .on_change(move |next, _, window, cx| on_toggle(next, window, cx))
            .w(px(52.))
            .h(px(32.))
            .rounded_full()
            .bg(track_bg)
            .border_2()
            .border_color(track_border)
            .flex()
            .items_center()
            .cursor_pointer()
            .child(
                div()
                    .relative()
                    .left(thumb_x)
                    .size(thumb_size)
                    .rounded_full()
                    .bg(thumb_bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(checked, |el| {
                        el.child(Icon::new(IconName::Check).size(px(14.)).text_color(icon_color))
                    }),
            )
    }
}

impl Render for ConverterView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let roles = crate::theme::color_roles(cx);
        let tokens = crate::theme::semantic_tokens(cx);
        let weak = cx.entity().downgrade();
        let on_close = self.on_close.clone();

        let header = render_panel_header(
            "converter-close",
            SharedString::new_static("Convert"),
            None,
            &tokens,
            move |_: &ClickEvent, _window, cx| on_close(cx),
        );

        let search_bar = render_panel_search_field(&self.search_input, Some(IconName::Search), &tokens);

        let selected_target = self.selected_target.and_then(|i| self.targets.get(i).copied());
        let can_convert = !self.running && !self.jobs.is_empty() && selected_target.is_some();

        // Group filtered targets by category in canonical display order.
        let mut category_groups: Vec<(FormatCategory, Vec<usize>)> = Vec::new();
        for cat in FormatCategory::DISPLAY_ORDER {
            let indices: Vec<usize> = self
                .filtered_targets
                .iter()
                .copied()
                .filter(|&i| self.targets[i].category == cat)
                .collect();
            if !indices.is_empty() {
                category_groups.push((cat, indices));
            }
        }

        let overwrite = self.options.overwrite;
        let quality = self.options.quality;

        div()
            .id("converter-view")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .flex()
            .flex_col()
            .min_h(px(0.))
            .child(header)
            .child(search_bar)
            .child(
                div()
                    .id("converter-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .px(tokens.spacing.lg)
                    .py(tokens.spacing.md)
                    .flex()
                    .flex_col()
                    .gap(tokens.spacing.lg)
                    // 1. Source files summary & live status
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(tokens.spacing.sm)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(self.render_section_pill(
                                        AssetIcon::File,
                                        "Source",
                                        cx,
                                    ))
                                    .child(
                                        div()
                                            .text_size(tokens.typography.xs.size)
                                            .text_color(roles.on_surface_variant())
                                            .child(self.summary_label.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .children(self.jobs.iter().enumerate().map(|(ix, job)| {
                                        let (top_r, bot_r) = m3_group_radii(ix, self.jobs.len());
                                        let status_el = match &job.status {
                                            JobStatus::Pending => div()
                                                .px(px(8.))
                                                .py(px(2.))
                                                .rounded_full()
                                                .bg(roles.on_surface().alpha(0.08))
                                                .text_size(tokens.typography.xs.size)
                                                .text_color(roles.on_surface_variant())
                                                .child(job.ext_badge.clone()),
                                            JobStatus::Converting => div()
                                                .px(px(8.))
                                                .py(px(2.))
                                                .rounded_full()
                                                .bg(roles.primary_container())
                                                .text_size(tokens.typography.xs.size)
                                                .text_color(roles.on_primary_container())
                                                .child("Converting…"),
                                            JobStatus::Done(out_name) => div()
                                                .px(px(8.))
                                                .py(px(2.))
                                                .rounded_full()
                                                .bg(roles.primary_container())
                                                .text_size(tokens.typography.xs.size)
                                                .text_color(roles.on_primary_container())
                                                .child(format!("✓ {out_name}")),
                                            JobStatus::Failed(err) => div()
                                                .px(px(8.))
                                                .py(px(2.))
                                                .rounded_full()
                                                .bg(roles.error_container())
                                                .text_size(tokens.typography.xs.size)
                                                .text_color(roles.on_error_container())
                                                .child(err.clone()),
                                            JobStatus::Cancelled => div()
                                                .px(px(8.))
                                                .py(px(2.))
                                                .rounded_full()
                                                .bg(roles.on_surface().alpha(0.08))
                                                .text_size(tokens.typography.xs.size)
                                                .text_color(roles.on_surface_variant())
                                                .child("Cancelled"),
                                        };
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
                                                    .child(job.name.clone()),
                                            )
                                            .child(status_el)
                                    })),
                            ),
                    )
                    // 2. Target format picker (grouped by category)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(tokens.spacing.md)
                            .when(category_groups.is_empty(), |el| {
                                el.child(placeholder(
                                    &tokens,
                                    AssetIcon::Repeat,
                                    "No matching target formats",
                                    "Try clearing the format filter.",
                                ))
                            })
                            .children(category_groups.into_iter().map(|(cat, indices)| {
                                let weak = weak.clone();
                                let cat_icon = match cat {
                                    FormatCategory::Image => AssetIcon::Image,
                                    FormatCategory::Video => AssetIcon::Video,
                                    FormatCategory::Audio => AssetIcon::Music,
                                    FormatCategory::Document => AssetIcon::FileText,
                                    FormatCategory::Data => AssetIcon::FileCode,
                                    FormatCategory::Archive => AssetIcon::Archive,
                                    FormatCategory::Encoding | FormatCategory::Other => {
                                        AssetIcon::Binary
                                    }
                                };
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(tokens.spacing.sm)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .child(self.render_section_pill(
                                                cat_icon,
                                                cat.label(),
                                                cx,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .gap(tokens.spacing.xs)
                                            .children(indices.into_iter().map(|idx| {
                                                let target = self.targets[idx];
                                                let active = self.selected_target == Some(idx);
                                                let weak = weak.clone();
                                                div()
                                                    .id(("conv-fmt", idx))
                                                    .cursor_pointer()
                                                    .px(tokens.spacing.md)
                                                    .py(px(8.))
                                                    .rounded(px(12.))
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
                                                    .hover(|s| {
                                                        s.bg(if active {
                                                            roles.primary()
                                                        } else {
                                                            roles.surface_container_highest()
                                                        })
                                                    })
                                                    .text_size(tokens.typography.sm.size)
                                                    .font_weight(if active {
                                                        FontWeight::SEMIBOLD
                                                    } else {
                                                        FontWeight::MEDIUM
                                                    })
                                                    .on_click(move |_, _, cx| {
                                                        let _ = weak.update(cx, |view, cx| {
                                                            view.selected_target = Some(idx);
                                                            cx.notify();
                                                        });
                                                    })
                                                    .child(target.label)
                                            })),
                                    )
                            })),
                    )
                    // 3. Options (M3 Expressive segmented cards)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(tokens.spacing.sm)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .child(self.render_section_pill(
                                        AssetIcon::SlidersHorizontal,
                                        "Options",
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    // Quality preset card
                                    .child({
                                        let (top_r, bot_r) = m3_group_radii(0, 2);
                                        let weak = weak.clone();
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(tokens.spacing.md)
                                            .px(tokens.spacing.md)
                                            .py(px(16.))
                                            .rounded_t(top_r)
                                            .rounded_b(bot_r)
                                            .bg(roles.surface_container_high())
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .child(
                                                        div()
                                                            .text_size(tokens.typography.sm.size)
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(roles.on_surface())
                                                            .child("Quality"),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(tokens.typography.xs.size)
                                                            .text_color(roles.on_surface_variant())
                                                            .child(
                                                                selected_target
                                                                    .map(|t| t.engine)
                                                                    .unwrap_or("Engine"),
                                                            ),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.))
                                                    .children(QualityPreset::ALL.into_iter().enumerate().map(
                                                        |(ix, preset)| {
                                                            let active = quality == preset;
                                                            let weak = weak.clone();
                                                            div()
                                                                .id(("conv-qual", ix))
                                                                .cursor_pointer()
                                                                .px(px(10.))
                                                                .py(px(6.))
                                                                .rounded_full()
                                                                .bg(if active {
                                                                    roles.primary_container()
                                                                } else {
                                                                    roles.surface_container_highest()
                                                                })
                                                                .text_color(if active {
                                                                    roles.on_primary_container()
                                                                } else {
                                                                    roles.on_surface_variant()
                                                                })
                                                                .text_size(tokens.typography.xs.size)
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .on_click(move |_, _, cx| {
                                                                    let _ = weak.update(cx, |view, cx| {
                                                                        view.options.quality = preset;
                                                                        cx.notify();
                                                                    });
                                                                })
                                                                .child(preset.label())
                                                        },
                                                    )),
                                            )
                                    })
                                    // Overwrite switch card
                                    .child({
                                        let (top_r, bot_r) = m3_group_radii(1, 2);
                                        let weak = weak.clone();
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(tokens.spacing.md)
                                            .px(tokens.spacing.md)
                                            .py(px(16.))
                                            .rounded_t(top_r)
                                            .rounded_b(bot_r)
                                            .bg(roles.surface_container_high())
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .child(
                                                        div()
                                                            .text_size(tokens.typography.sm.size)
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(roles.on_surface())
                                                            .child("Overwrite existing"),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(tokens.typography.xs.size)
                                                            .text_color(roles.on_surface_variant())
                                                            .child("Replace files with same name"),
                                                    ),
                                            )
                                            .child(self.render_m3_switch(
                                                "conv-overwrite",
                                                overwrite,
                                                move |next, _, cx| {
                                                    let _ = weak.update(cx, |view, cx| {
                                                        view.options.overwrite = next;
                                                        cx.notify();
                                                    });
                                                },
                                                cx,
                                            ))
                                    }),
                            ),
                    ),
            )
            // Bottom action bar
            .child(
                div()
                    .px(tokens.spacing.lg)
                    .py(tokens.spacing.md)
                    .border_t_1()
                    .border_color(roles.outline_variant().alpha(0.35))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(tokens.spacing.sm)
                    .child(
                        div()
                            .text_size(tokens.typography.xs.size)
                            .text_color(roles.on_surface_variant())
                            .child(if self.running {
                                SharedString::from(format!(
                                    "Converting {}/{}…",
                                    self.completed_count + self.failed_count + 1,
                                    self.jobs.len()
                                ))
                            } else if self.completed_count > 0 || self.failed_count > 0 {
                                SharedString::from(format!(
                                    "{} done, {} failed",
                                    self.completed_count, self.failed_count
                                ))
                            } else if let Some(target) = selected_target {
                                SharedString::from(format!("→ .{} ({})", target.extension, target.engine))
                            } else {
                                SharedString::new_static("Select a target format")
                            }),
                    )
                    .child(if self.running {
                        let weak = weak.clone();
                        Button::new("conv-cancel")
                            .danger()
                            .with_size(Size::Small)
                            .label("Cancel")
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |view, cx| view.cancel_conversion(cx));
                            })
                    } else {
                        let weak = weak.clone();
                        Button::new("conv-run")
                            .primary()
                            .with_size(Size::Small)
                            .disabled(!can_convert)
                            .label("Convert")
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |view, cx| view.start_conversion(cx));
                            })
                    }),
            )
    }
}
