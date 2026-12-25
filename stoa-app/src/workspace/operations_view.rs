use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use gpui::prelude::*;
use gpui::{
    ClickEvent, Context, EventEmitter, FontWeight, IntoElement, Render, SharedString, Window, div,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::progress::Progress;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Sizable as _, Size};
use stoa_core::api::{Operation, OperationState};

use crate::chrome::{MessageKind, banner};
use crate::dialogs::{ProgressState, operation_label, operation_path};
use crate::display::format_size;
use stoa_app::operations_journal::SavedOperation;

fn is_byte_progress(operation: &Operation) -> bool {
    matches!(operation, Operation::Copy { .. } | Operation::Move { .. })
}

fn format_progress_counter(byte_progress: bool, done: u64, total: u64, pct: u32) -> SharedString {
    if total == 0 {
        return SharedString::from(format!("{pct}%"));
    }
    if byte_progress {
        SharedString::from(format!(
            "{} / {} · {pct}%",
            format_size(done),
            format_size(total)
        ))
    } else {
        SharedString::from(format!("{done} / {total} · {pct}%"))
    }
}

const PENDING_PREVIEW_LIMIT: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OperationsEvent {
    Pause,
    Resume,
    Cancel,
    ResumeSaved(u64),
    DiscardSaved(u64),
    ResumeAllSaved,
    DiscardAllSaved,
}

struct OperationRow {
    label: SharedString,
    path: SharedString,
}

impl OperationRow {
    fn from_operation(operation: &Operation) -> Self {
        Self {
            label: SharedString::from(operation_label(operation)),
            path: SharedString::from(
                operation_path(operation)
                    .map(|path| path.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            ),
        }
    }
}

struct SavedOperationRow {
    id: u64,
    label: SharedString,
    path: SharedString,
    progress_text: Option<SharedString>,
}

impl SavedOperationRow {
    fn from_saved(saved: &SavedOperation) -> Self {
        let row = OperationRow::from_operation(&saved.operation);
        let progress_text = (saved.total > 0).then(|| {
            let pct = ((saved.done as f64 / saved.total as f64) * 100.0)
                .clamp(0.0, 100.0)
                .round() as u32;
            format_progress_counter(
                is_byte_progress(&saved.operation),
                saved.done,
                saved.total,
                pct,
            )
        });
        Self {
            id: saved.id,
            label: row.label,
            path: row.path,
            progress_text,
        }
    }
}

struct ActiveOperation {
    label: SharedString,
    base_path: SharedString,
    byte_progress: bool,
    path_text: SharedString,
    counter_text: SharedString,
    summary_text: SharedString,
    state_label: &'static str,
    percent: f32,
    paused: bool,
    terminal: bool,
    failure_text: Option<SharedString>,
}

impl ActiveOperation {
    fn new(row: OperationRow, byte_progress: bool) -> Self {
        let progress = ProgressState::new(1);
        let mut active = Self {
            label: row.label,
            base_path: row.path,
            byte_progress,
            path_text: SharedString::default(),
            counter_text: SharedString::default(),
            summary_text: SharedString::default(),
            state_label: progress.state_label(),
            percent: progress.percent(),
            paused: false,
            terminal: false,
            failure_text: None,
        };
        active.apply_progress(&progress);
        active
    }

    fn apply_progress(&mut self, progress: &ProgressState) {
        self.percent = progress.percent().clamp(0.0, 100.0);
        self.state_label = progress.state_label();
        self.paused = progress.is_paused();
        self.terminal = progress.is_terminal();
        let pct = self.percent.round() as u32;
        if progress.state == OperationState::Queued {
            self.counter_text = SharedString::from("0%");
            self.summary_text = SharedString::from(format!("0% · {}", progress.state_label()));
        } else {
            self.counter_text =
                format_progress_counter(self.byte_progress, progress.done, progress.total, pct);
            self.summary_text =
                SharedString::from(format!("{} · {}", self.counter_text, progress.state_label()));
        }
        self.path_text = progress
            .path
            .as_ref()
            .map(|path| SharedString::from(path.to_string_lossy().into_owned()))
            .unwrap_or_else(|| self.base_path.clone());
        self.failure_text = progress
            .failure
            .as_ref()
            .map(|failure| SharedString::from(failure.to_string()));
    }
}

pub struct OperationsView {
    active: Option<ActiveOperation>,
    unfinished: Vec<SavedOperationRow>,
    pending: Vec<OperationRow>,
    more_label: Option<SharedString>,
    queue_summary: Option<SharedString>,
    progress_state: Option<Arc<Mutex<ProgressState>>>,
    cached: ProgressState,
}

impl OperationsView {
    pub fn new() -> Self {
        Self {
            active: None,
            unfinished: Vec::new(),
            pending: Vec::new(),
            more_label: None,
            queue_summary: None,
            progress_state: None,
            cached: ProgressState::default(),
        }
    }

    pub fn set_unfinished(&mut self, saved: &[SavedOperation], cx: &mut Context<Self>) {
        self.unfinished = saved.iter().map(SavedOperationRow::from_saved).collect();
        cx.notify();
    }

    /// Replaces the display snapshot after the active operation or the pending
    /// queue head changes. Formatting happens here, never in `render`.
    pub fn set_queue(
        &mut self,
        active: Option<&Operation>,
        pending: &VecDeque<Operation>,
        cx: &mut Context<Self>,
    ) {
        self.active = active.map(|operation| {
            ActiveOperation::new(
                OperationRow::from_operation(operation),
                is_byte_progress(operation),
            )
        });
        self.progress_state = None;
        self.cached = ProgressState::default();
        self.pending = pending
            .iter()
            .take(PENDING_PREVIEW_LIMIT)
            .map(OperationRow::from_operation)
            .collect();
        self.more_label = more_label(pending.len());
        self.queue_summary = queue_summary(pending.len());
        cx.notify();
    }

    /// Appends a queued operation without rebuilding the visible rows.
    pub fn push_pending(&mut self, operation: &Operation, total: usize, cx: &mut Context<Self>) {
        let mut changed = false;
        if self.pending.len() < PENDING_PREVIEW_LIMIT {
            self.pending.push(OperationRow::from_operation(operation));
            changed = true;
        }
        let more = more_label(total);
        if more != self.more_label {
            self.more_label = more;
            changed = true;
        }
        let summary = queue_summary(total);
        if summary != self.queue_summary {
            self.queue_summary = summary;
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    pub fn bind_progress(&mut self, state: Arc<Mutex<ProgressState>>, cx: &mut Context<Self>) {
        self.progress_state = Some(state.clone());
        let snapshot = state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        self.cached = ProgressState::default();
        self.apply_progress(snapshot, cx);
    }

    pub fn set_progress(
        &mut self,
        state: &Arc<Mutex<ProgressState>>,
        snapshot: ProgressState,
        cx: &mut Context<Self>,
    ) {
        if !self
            .progress_state
            .as_ref()
            .is_some_and(|bound| Arc::ptr_eq(bound, state))
        {
            return;
        }
        self.apply_progress(snapshot, cx);
    }

    fn apply_progress(&mut self, snapshot: ProgressState, cx: &mut Context<Self>) {
        if snapshot == self.cached {
            return;
        }
        self.cached = snapshot.clone();
        if let Some(active) = self.active.as_mut() {
            active.apply_progress(&snapshot);
            cx.notify();
        }
    }
}

fn more_label(total: usize) -> Option<SharedString> {
    let hidden = total.saturating_sub(PENDING_PREVIEW_LIMIT);
    (hidden > 0).then(|| SharedString::from(format!("and {hidden} more queued")))
}

fn queue_summary(total: usize) -> Option<SharedString> {
    (total > 0).then(|| SharedString::from(format!("{total} queued")))
}

impl EventEmitter<OperationsEvent> for OperationsView {}

impl Render for OperationsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = stoa_app::theme::semantic_tokens(cx);
        let spacing = &tokens.spacing;
        let empty =
            self.active.is_none() && self.pending.is_empty() && self.unfinished.is_empty();

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(spacing.md)
            .min_w_0()
            .mx(spacing.md)
            .px(spacing.lg)
            .py(spacing.md)
            .child(
                div()
                    .truncate()
                    .text_size(tokens.typography.xl.size)
                    .line_height(tokens.typography.xl.line_height)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Operations"),
            )
            .when_some(self.queue_summary.clone(), |row, summary| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .text_size(tokens.typography.sm.size)
                        .text_color(tokens.colors.muted_foreground)
                        .child(summary),
                )
            });

        let panel = div()
            .id("stoa-operations-panel")
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .pt(spacing.md)
            .gap(spacing.sm)
            .border_l(spacing.hairline)
            .border_color(tokens.colors.border)
            .bg(tokens.colors.surface)
            .text_color(tokens.colors.foreground)
            .child(header);

        if empty {
            return panel.child(crate::chrome::placeholder(
                &tokens,
                gpui_kit_assets::IconName::ListTodo,
                "No operations yet",
                "Queued file operations will appear here.",
            ));
        }

        let mut body = div()
            .id("operations-list")
            .flex()
            .flex_col()
            .gap(spacing.sm);

        if !self.unfinished.is_empty() {
            let mut section = div()
                .mx(spacing.md)
                .flex()
                .flex_col()
                .gap(spacing.sm)
                .px(spacing.lg)
                .py(spacing.md)
                .rounded(tokens.radius.lg)
                .bg(tokens.colors.muted.alpha(0.35))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(spacing.sm)
                        .child(
                            div()
                                .text_size(tokens.typography.sm.size)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.colors.muted_foreground)
                                .child("Unfinished"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(spacing.xs)
                                .child(
                                    Button::new("operations-resume-all")
                                        .primary()
                                        .rounded_full()
                                        .with_size(Size::Small)
                                        .label("Resume all")
                                        .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                                            cx.emit(OperationsEvent::ResumeAllSaved);
                                        })),
                                )
                                .child(
                                    Button::new("operations-discard-all")
                                        .ghost()
                                        .rounded_full()
                                        .with_size(Size::Small)
                                        .label("Discard all")
                                        .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                                            cx.emit(OperationsEvent::DiscardAllSaved);
                                        })),
                                ),
                        ),
                );
            for saved in &self.unfinished {
                let id = saved.id;
                section = section.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(spacing.xs)
                        .py(spacing.xs)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(spacing.sm)
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .truncate()
                                        .text_size(tokens.typography.md.size)
                                        .font_weight(tokens.typography.md.weight)
                                        .child(saved.label.clone()),
                                )
                                .when_some(saved.progress_text.clone(), |row, pct| {
                                    row.child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(tokens.typography.sm.size)
                                            .text_color(tokens.colors.muted_foreground)
                                            .child(pct),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(tokens.typography.sm.size)
                                .text_color(tokens.colors.muted_foreground)
                                .child(saved.path.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(spacing.xs)
                                .child(
                                    Button::new(("operations-discard-saved", id))
                                        .ghost()
                                        .rounded_full()
                                        .with_size(Size::Small)
                                        .label("Discard")
                                        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                            cx.emit(OperationsEvent::DiscardSaved(id));
                                        })),
                                )
                                .child(
                                    Button::new(("operations-resume-saved", id))
                                        .primary()
                                        .rounded_full()
                                        .with_size(Size::Small)
                                        .label("Resume")
                                        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                            cx.emit(OperationsEvent::ResumeSaved(id));
                                        })),
                                ),
                        ),
                );
            }
            body = body.child(section);
        }

        if let Some(active) = &self.active {
            let paused = active.paused;
            body = body.child(
                div()
                    .mx(spacing.md)
                    .flex()
                    .flex_col()
                    .gap(spacing.md)
                    .px(spacing.lg)
                    .py(spacing.lg)
                    .rounded(tokens.radius.lg)
                    .bg(tokens.colors.muted.alpha(0.45))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(spacing.sm)
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_size(tokens.typography.md.size)
                                    .font_weight(tokens.typography.md.weight)
                                    .child(active.label.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(tokens.typography.sm.size)
                                    .text_color(tokens.colors.muted_foreground)
                                    .child(active.counter_text.clone()),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(tokens.typography.sm.size)
                            .text_color(tokens.colors.muted_foreground)
                            .child(active.path_text.clone()),
                    )
                    .child(
                        Progress::new("operations-progress")
                            .value(active.percent)
                            .accessibility_label(active.summary_text.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(spacing.sm)
                            .child(
                                div()
                                    .text_size(tokens.typography.sm.size)
                                    .text_color(tokens.colors.muted_foreground)
                                    .child(active.state_label),
                            )
                            .when(!active.terminal, |row| {
                                row.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(spacing.xs)
                                        .child(if paused {
                                            Button::new("operations-resume")
                                                .primary()
                                                .rounded_full()
                                                .with_size(Size::Medium)
                                                .label("Resume")
                                                .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                                                    cx.emit(OperationsEvent::Resume);
                                                }))
                                        } else {
                                            Button::new("operations-pause")
                                                .ghost()
                                                .rounded_full()
                                                .with_size(Size::Medium)
                                                .label("Pause")
                                                .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                                                    cx.emit(OperationsEvent::Pause);
                                                }))
                                        })
                                        .child(
                                            Button::new("operations-cancel")
                                                .ghost()
                                                .rounded_full()
                                                .with_size(Size::Medium)
                                                .label("Cancel")
                                                .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                                                    cx.emit(OperationsEvent::Cancel);
                                                })),
                                        ),
                                )
                            }),
                    )
                    .when_some(active.failure_text.clone(), |card, failure| {
                        card.child(banner("operations-failure", MessageKind::Error, failure, cx))
                    }),
            );
        }

        let hover = tokens.colors.muted.alpha(0.5);
        for row in &self.pending {
            body = body.child(
                div()
                    .mx(spacing.md)
                    .flex()
                    .flex_col()
                    .gap(spacing.xs)
                    .px(spacing.lg)
                    .py(spacing.sm)
                    .rounded(tokens.radius.full)
                    .hover(move |s| s.bg(hover))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(spacing.sm)
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_size(tokens.typography.md.size)
                                    .font_weight(tokens.typography.md.weight)
                                    .child(row.label.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(tokens.typography.sm.size)
                                    .text_color(tokens.colors.muted_foreground)
                                    .child("Queued"),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(tokens.typography.sm.size)
                            .text_color(tokens.colors.muted_foreground)
                            .child(row.path.clone()),
                    ),
            );
        }
        if let Some(more) = self.more_label.clone() {
            body = body.child(
                div()
                    .mx(spacing.md)
                    .px(spacing.lg)
                    .py(spacing.sm)
                    .text_size(tokens.typography.sm.size)
                    .text_color(tokens.colors.muted_foreground)
                    .child(more),
            );
        }

        panel.child(
            div()
                .id("operations-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .pb(spacing.xl)
                .child(body),
        )
    }
}
