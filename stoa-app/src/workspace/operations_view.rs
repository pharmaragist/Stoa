use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use gpui::prelude::*;
use gpui::{
    ClickEvent, Context, EventEmitter, FontWeight, IntoElement, Render, SharedString, Window,
    div,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::progress::Progress;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Sizable as _, Size};
use stoa_core::api::Operation;

use crate::chrome::{MessageKind, banner};
use crate::dialogs::{ProgressState, operation_label, operation_path};

const PENDING_PREVIEW_LIMIT: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OperationsEvent {
    Cancel,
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

struct ActiveOperation {
    label: SharedString,
    base_path: SharedString,
    path_text: SharedString,
    counter_text: SharedString,
    summary_text: SharedString,
    state_label: &'static str,
    percent: f32,
    terminal: bool,
    failure_text: Option<SharedString>,
}

impl ActiveOperation {
    fn new(row: OperationRow) -> Self {
        let progress = ProgressState::new(1);
        let mut active = Self {
            label: row.label,
            base_path: row.path,
            path_text: SharedString::default(),
            counter_text: SharedString::default(),
            summary_text: SharedString::default(),
            state_label: progress.state_label(),
            percent: progress.percent(),
            terminal: false,
            failure_text: None,
        };
        active.apply_progress(&progress);
        active
    }

    fn apply_progress(&mut self, progress: &ProgressState) {
        self.percent = progress.percent();
        self.state_label = progress.state_label();
        self.terminal = progress.is_terminal();
        self.counter_text = SharedString::from(format!("{} / {}", progress.done, progress.total));
        self.summary_text = SharedString::from(format!(
            "{} of {} · {}",
            progress.done,
            progress.total,
            progress.state_label()
        ));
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
            pending: Vec::new(),
            more_label: None,
            queue_summary: None,
            progress_state: None,
            cached: ProgressState::default(),
        }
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
            ActiveOperation::new(OperationRow::from_operation(operation))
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
        let empty = self.active.is_none() && self.pending.is_empty();

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(spacing.sm)
            .min_w_0()
            .px(spacing.lg)
            .py(spacing.md)
            .border_b(spacing.hairline)
            .border_color(tokens.colors.border)
            .child(
                div()
                    .truncate()
                    .text_size(tokens.typography.lg.size)
                    .line_height(tokens.typography.lg.line_height)
                    .font_weight(FontWeight::MEDIUM)
                    .child("Operations"),
            )
            .when_some(self.queue_summary.clone(), |row, summary| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .text_size(tokens.typography.xs.size)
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
            .border_l(spacing.hairline)
            .border_color(tokens.colors.border)
            .bg(tokens.colors.background)
            .child(header);

        let panel = if empty {
            panel.child(crate::chrome::placeholder(
                &tokens,
                gpui_kit_assets::IconName::ListTodo,
                "No operations yet",
                "Queued file operations will appear here.",
            ))
        } else {
            let mut body = div()
                .id("operations-list")
                .flex()
                .flex_col()
                .gap(spacing.sm);

            if let Some(active) = &self.active {
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(spacing.sm)
                        .p(spacing.md)
                        .rounded(tokens.radius.md)
                        .border_1()
                        .border_color(tokens.colors.border.opacity(0.65))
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
                                        .text_size(tokens.typography.sm.size)
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(active.label.clone()),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(tokens.typography.xs.size)
                                        .text_color(tokens.colors.muted_foreground)
                                        .child(active.counter_text.clone()),
                                ),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(tokens.typography.xs.size)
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
                                        .text_size(tokens.typography.xs.size)
                                        .text_color(tokens.colors.muted_foreground)
                                        .child(active.state_label),
                                )
                                .when(!active.terminal, |row| {
                                    row.child(
                                        Button::new("operations-cancel")
                                            .ghost()
                                            .with_size(Size::Small)
                                            .label("Cancel")
                                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                                                cx.emit(OperationsEvent::Cancel);
                                            })),
                                    )
                                }),
                        )
                        .when_some(active.failure_text.clone(), |card, failure| {
                            card.child(banner("operations-failure", MessageKind::Error, failure, cx))
                        }),
                );
            }

            for row in &self.pending {
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(spacing.xs)
                        .px(spacing.sm)
                        .py(spacing.xs)
                        .rounded(tokens.radius.md)
                        .bg(tokens.colors.surface)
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
                                        .text_size(tokens.typography.sm.size)
                                        .child(row.label.clone()),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(tokens.typography.xs.size)
                                        .text_color(tokens.colors.muted_foreground)
                                        .child("Queued"),
                                ),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(tokens.typography.xs.size)
                                .text_color(tokens.colors.muted_foreground)
                                .child(row.path.clone()),
                        ),
                );
            }
            if let Some(more) = self.more_label.clone() {
                body = body.child(
                    div()
                        .text_size(tokens.typography.xs.size)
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
                    .px(spacing.md)
                    .pb(spacing.md)
                    .child(body),
            )
        };

        panel
    }
}
