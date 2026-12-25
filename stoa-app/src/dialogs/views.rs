use std::cell::Cell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Action, App, AppContext as _, ClickEvent, Context, Entity, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Window, div,
};
use gpui_component::FocusTrapElement as _;
use gpui_component::WindowExt as _;
use gpui_component::button::Button;
use gpui_component::checkbox::Checkbox;
use gpui_component::dialog::DialogFooter;

use crate::chrome::{
    MessageKind, banner, choice as choice_button, danger as danger_button, dialog_path_box,
    dialog_surface, dialog_text, dialog_title, filled as filled_button,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::progress::Progress;
use gpui_component::scroll::ScrollableElement as _;
use stoa_core::api::{CancelHandle, Conflict, ConflictReason, Operation};

use crate::actions::{
    ApplyToAll, Cancel as CancelDialogAction, CancelOperation as CancelOperationAction,
    Confirm as ConfirmDialogAction, OverwriteConflict, RenameConflict, SkipConflict,
};
use crate::dialogs::actions::DIALOG_CONTEXT;
use crate::dialogs::cancel::{CancelOperation, OperationId, request_cancel};
use crate::dialogs::state::{
    BatchRenameCommit, BatchRenameState, ConflictAction, ConflictChoiceState, ConflictDecision,
    DeleteConfirmation, InlineRenameState, OperationFailure, ProgressState, RenameCommit,
};

type DialogHandler = Rc<dyn Fn(&mut Window, &mut App) -> bool>;
type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

fn action_listener<A, F>(handler: Rc<F>) -> impl Fn(&A, &mut Window, &mut App) + 'static
where
    A: Action,
    F: Fn(&A, &mut Window, &mut App) + 'static,
{
    move |action, window, cx| handler(action, window, cx)
}

// One handler owns the decision; content, footer, buttons, and keyboard all
// dispatch through it. The guard drops duplicate events within the same turn.
fn idempotent_handler(guard: Rc<Cell<bool>>, handler: DialogHandler) -> DialogHandler {
    Rc::new(move |window, cx| {
        if guard.replace(true) {
            return false;
        }
        let handled = handler(window, cx);
        let guard = guard.clone();
        cx.defer(move |_| guard.set(false));
        handled
    })
}

fn close_click(handler: DialogHandler) -> ClickHandler {
    Rc::new(move |_, window, cx| {
        if handler(window, cx) {
            window.close_dialog(cx);
        }
    })
}

fn click_listener(handler: ClickHandler) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    move |event, window, cx| handler(event, window, cx)
}

fn progress_lock(state: &Arc<Mutex<ProgressState>>) -> std::sync::MutexGuard<'_, ProgressState> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn conflict_reason(reason: ConflictReason) -> (&'static str, &'static str) {
    match reason {
        ConflictReason::Exists => (
            "A file with this name already exists",
            "Choose what to do with the existing item before continuing.",
        ),
        ConflictReason::SameFile => (
            "Source and destination are the same file",
            "The item is already in this folder.",
        ),
        ConflictReason::DestinationInsideSource => (
            "The destination is inside the source folder",
            "A folder cannot be copied or moved into itself.",
        ),
        ConflictReason::CrossDevice => (
            "The destination is on another device",
            "This operation cannot move items across filesystems.",
        ),
        ConflictReason::PermissionDenied => (
            "Permission denied",
            "The current user cannot modify this location.",
        ),
        ConflictReason::MissingSource => (
            "The source item no longer exists",
            "It may have been moved or deleted since the list was loaded.",
        ),
    }
}

pub fn open_conflict_dialog(
    window: &mut Window,
    cx: &mut App,
    conflicts: Vec<Conflict>,
    on_resolve: impl Fn(Vec<ConflictDecision>, &mut Window, &mut App) + 'static,
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
) {
    let state = cx.new(|_| ConflictChoiceState::new(conflicts));
    let input = cx.new(|cx| InputState::new(window, cx).placeholder("New name"));
    let scope_focus = cx.focus_handle();
    let resolve = Rc::new(on_resolve);
    let cancel = Rc::new(on_cancel);
    let initial_focus = Rc::new(Cell::new(true));

    let confirm = idempotent_handler(Rc::new(Cell::new(false)), {
        let state = state.clone();
        let input = input.clone();
        let callback = resolve.clone();
        Rc::new(move |window: &mut Window, cx: &mut App| -> bool {
            let name = input.read(cx).value().to_string();
            state.update(cx, |current, _| current.set_rename_to(name));
            match state.update(cx, |current, _| current.confirm()) {
                Some(decisions) => {
                    callback(decisions, window, cx);
                    true
                }
                None => {
                    cx.notify(state.entity_id());
                    false
                }
            }
        })
    });

    let dismiss = idempotent_handler(Rc::new(Cell::new(false)), {
        let state = state.clone();
        let callback = cancel.clone();
        Rc::new(move |window: &mut Window, cx: &mut App| -> bool {
            state.update(cx, |current, _| current.cancel());
            callback(window, cx);
            true
        })
    });

    let on_confirm = {
        let confirm = confirm.clone();
        Rc::new(
            move |_: &ConfirmDialogAction, window: &mut Window, cx: &mut App| {
                if confirm(window, cx) {
                    window.close_dialog(cx);
                }
            },
        )
    };
    let on_cancel = {
        let dismiss = dismiss.clone();
        Rc::new(
            move |_: &CancelDialogAction, window: &mut Window, cx: &mut App| {
                if dismiss(window, cx) {
                    window.close_dialog(cx);
                }
            },
        )
    };
    let on_cancel_operation = {
        let dismiss = dismiss.clone();
        Rc::new(
            move |_: &CancelOperationAction, window: &mut Window, cx: &mut App| {
                if dismiss(window, cx) {
                    window.close_dialog(cx);
                }
            },
        )
    };
    let on_skip = {
        let state = state.clone();
        Rc::new(move |_: &SkipConflict, _: &mut Window, cx: &mut App| {
            state.update(cx, |current, _| current.set_action(ConflictAction::Skip));
        })
    };
    let on_overwrite = {
        let state = state.clone();
        Rc::new(move |_: &OverwriteConflict, _: &mut Window, cx: &mut App| {
            state.update(cx, |current, _| {
                current.set_action(ConflictAction::Overwrite)
            });
        })
    };
    let on_rename = {
        let state = state.clone();
        let input = input.clone();
        Rc::new(
            move |_: &RenameConflict, window: &mut Window, cx: &mut App| {
                state.update(cx, |current, _| current.set_action(ConflictAction::Rename));
                input.focus_handle(cx).focus(window, cx);
            },
        )
    };
    let on_apply_to_all = {
        let state = state.clone();
        Rc::new(move |_: &ApplyToAll, _: &mut Window, cx: &mut App| {
            let next = !state.read(cx).apply_to_all;
            state.update(cx, |current, _| current.set_apply_to_all(next));
        })
    };

    let confirm_click = close_click(confirm.clone());
    let dismiss_click = close_click(dismiss.clone());

    window.open_dialog(cx, move |dialog, window, cx| {
        if initial_focus.replace(false) {
            input.focus_handle(cx).focus(window, cx);
        }
        let tokens = crate::theme::semantic_tokens(cx);
        let (current, has_current, error, apply_to_all, action, position_label) = {
            let state = state.read(cx);
            let current = state
                .current()
                .map(|conflict| conflict.reason)
                .zip(state.current_path.clone());
            (
                current,
                state.has_next(),
                state.error.clone(),
                state.apply_to_all,
                state.action,
                state.position_label.clone(),
            )
        };
        let select_skip = state.clone();
        let select_overwrite = state.clone();
        let select_rename = state.clone();
        let toggle_all = state.clone();
        let confirm_click = confirm_click.clone();
        let dismiss_click = dismiss_click.clone();
        dialog_surface(
            dialog
                .keyboard(false)
                .overlay_closable(false)
                .title(dialog_title("File conflict", cx))
                .child(
                    div()
                        .id("conflict-dialog-content")
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(tokens.spacing.md)
                        .track_focus(&scope_focus)
                        .key_context(DIALOG_CONTEXT)
                        .on_action(action_listener(on_confirm.clone()))
                        .on_action(action_listener(on_cancel.clone()))
                        .on_action(action_listener(on_cancel_operation.clone()))
                        .on_action(action_listener(on_skip.clone()))
                        .on_action(action_listener(on_overwrite.clone()))
                        .on_action(action_listener(on_rename.clone()))
                        .on_action(action_listener(on_apply_to_all.clone()))
                        .when_some(current, |body, (reason, path)| {
                            let (headline, detail) = conflict_reason(reason);
                            body.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(tokens.spacing.xs)
                                    .child(
                                        div()
                                            .text_size(tokens.typography.md.size)
                                            .child(headline),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .whitespace_normal()
                                            .text_size(tokens.typography.sm.size)
                                            .text_color(tokens.colors.muted_foreground)
                                            .child(detail),
                                    )
                                    .child(
                                        div()
                                            .mt(tokens.spacing.xs)
                                            .child(dialog_path_box(path, cx)),
                                    ),
                            )
                        })
                        .when(!has_current, |body| {
                            body.child(
                                div()
                                    .text_color(tokens.colors.muted_foreground)
                                    .child("No remaining conflicts"),
                            )
                        })
                        .when_some(position_label, |body, label| {
                            body.child(
                                div()
                                    .text_size(tokens.typography.xs.size)
                                    .text_color(tokens.colors.muted_foreground)
                                    .child(label),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(tokens.spacing.xs)
                                .child(
                                    div()
                                        .text_size(tokens.typography.xs.size)
                                        .text_color(tokens.colors.muted_foreground)
                                        .child("New name"),
                                )
                                .child(Input::new(&input)),
                        )
                        .when_some(error, |this, error| {
                            this.child(banner("conflict-error", MessageKind::Error, error, cx))
                        })
                        .child(
                            Checkbox::new("conflict-apply-to-all")
                                .label("Apply to all")
                                .checked(apply_to_all)
                                .on_click(move |checked, _, cx| {
                                    toggle_all.update(cx, |current, _| {
                                        current.set_apply_to_all(*checked)
                                    });
                                }),
                        ),
                )
                .footer(
                    div()
                        .id("conflict-dialog-footer")
                        .key_context(DIALOG_CONTEXT)
                        .on_action(action_listener(on_confirm.clone()))
                        .on_action(action_listener(on_cancel.clone()))
                        .on_action(action_listener(on_cancel_operation.clone()))
                        .on_action(action_listener(on_skip.clone()))
                        .on_action(action_listener(on_overwrite.clone()))
                        .on_action(action_listener(on_rename.clone()))
                        .on_action(action_listener(on_apply_to_all.clone()))
                        .child(
                            DialogFooter::new()
                                .flex_wrap()
                                .child(
                                    dialog_text("conflict-cancel", "Cancel", cx)
                                        .on_click(click_listener(dismiss_click)),
                                )
                                .child(
                                    choice_button(
                                        "conflict-skip",
                                        "Skip",
                                        action == ConflictAction::Skip,
                                        cx,
                                    )
                                    .on_click(
                                        move |_, _, cx| {
                                            select_skip.update(cx, |current, _| {
                                                current.set_action(ConflictAction::Skip)
                                            });
                                        },
                                    ),
                                )
                                .child(
                                    choice_button(
                                        "conflict-overwrite",
                                        "Overwrite",
                                        action == ConflictAction::Overwrite,
                                        cx,
                                    )
                                    .on_click(
                                        move |_, _, cx| {
                                            select_overwrite.update(cx, |current, _| {
                                                current.set_action(ConflictAction::Overwrite)
                                            });
                                        },
                                    ),
                                )
                                .child(
                                    choice_button(
                                        "conflict-rename",
                                        "Rename",
                                        action == ConflictAction::Rename,
                                        cx,
                                    )
                                    .on_click({
                                        let focus_input = input.clone();
                                        move |_, window, cx| {
                                            select_rename.update(cx, |current, _| {
                                                current.set_action(ConflictAction::Rename)
                                            });
                                            focus_input.focus_handle(cx).focus(window, cx);
                                        }
                                    }),
                                )
                                .child(
                                    filled_button("conflict-apply", "Apply", cx)
                                        .on_click(click_listener(confirm_click)),
                                ),
                        ),
                ),
            cx,
        )
    });
}

pub fn open_delete_confirmation(
    window: &mut Window,
    cx: &mut App,
    paths: Vec<PathBuf>,
    on_confirm: impl Fn(Operation, &mut Window, &mut App) + 'static,
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
) {
    let count = paths.len();
    let lines: Rc<[gpui::SharedString]> = Rc::from(
        paths
            .iter()
            .map(|path| gpui::SharedString::from(path.to_string_lossy().into_owned()))
            .collect::<Vec<_>>(),
    );
    let message = gpui::SharedString::from(if count == 1 {
        "This item will be permanently deleted. This cannot be undone.".to_owned()
    } else {
        format!(
            "These {count} items will be permanently deleted. This cannot be undone."
        )
    });
    let state = cx.new(|_| DeleteConfirmation::new(paths, true));
    let scope_focus = cx.focus_handle();
    let initial_focus = Cell::new(true);
    let confirm_callback = Rc::new(on_confirm);
    let cancel_callback = Rc::new(on_cancel);

    let confirm = idempotent_handler(Rc::new(Cell::new(false)), {
        let state = state.clone();
        let callback = confirm_callback.clone();
        Rc::new(move |window: &mut Window, cx: &mut App| -> bool {
            let Some(operation) = state.update(cx, |current, _| current.confirm()) else {
                return false;
            };
            callback(operation, window, cx);
            true
        })
    });
    let dismiss = idempotent_handler(Rc::new(Cell::new(false)), {
        let state = state.clone();
        let callback = cancel_callback.clone();
        Rc::new(move |window: &mut Window, cx: &mut App| -> bool {
            state.update(cx, |current, _| current.cancel());
            callback(window, cx);
            true
        })
    });

    let on_confirm = {
        let confirm = confirm.clone();
        Rc::new(
            move |_: &ConfirmDialogAction, window: &mut Window, cx: &mut App| {
                if confirm(window, cx) {
                    window.close_dialog(cx);
                }
            },
        )
    };
    let on_cancel = {
        let dismiss = dismiss.clone();
        Rc::new(
            move |_: &CancelDialogAction, window: &mut Window, cx: &mut App| {
                if dismiss(window, cx) {
                    window.close_dialog(cx);
                }
            },
        )
    };

    let confirm_click = close_click(confirm.clone());
    let dismiss_click = close_click(dismiss.clone());

    window.open_dialog(cx, move |dialog, window, cx| {
        if initial_focus.replace(false) {
            scope_focus.focus(window, cx);
        }
        let tokens = crate::theme::semantic_tokens(cx);
        let message = message.clone();
        let lines = lines.clone();
        let confirm_click = confirm_click.clone();
        let dismiss_click = dismiss_click.clone();
        dialog_surface(
            dialog
                .keyboard(false)
                .overlay_closable(false)
                .title(dialog_title("Delete permanently?", cx))
                .child(
                    div()
                        .id("delete-confirmation-content")
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(tokens.spacing.md)
                        .track_focus(&scope_focus)
                        .key_context(DIALOG_CONTEXT)
                        .on_action(action_listener(on_confirm.clone()))
                        .on_action(action_listener(on_cancel.clone()))
                        .child(
                            div()
                                .min_w_0()
                                .whitespace_normal()
                                .text_size(tokens.typography.md.size)
                                .child(message),
                        )
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .max_h(gpui::px(220.))
                                .overflow_y_scrollbar()
                                .flex()
                                .flex_col()
                                .gap(tokens.spacing.xxs)
                                .rounded(tokens.radius.md)
                                .bg(tokens.colors.muted)
                                .px(tokens.spacing.md)
                                .py(tokens.spacing.sm)
                                .text_size(tokens.typography.sm.size)
                                .text_color(tokens.colors.muted_foreground)
                                .children(
                                    lines
                                        .iter()
                                        .cloned()
                                        .map(|line| div().w_full().min_w_0().truncate().child(line)),
                                ),
                        ),
                )
                .footer(
                    div()
                        .id("delete-confirmation-footer")
                        .key_context(DIALOG_CONTEXT)
                        .on_action(action_listener(on_confirm.clone()))
                        .on_action(action_listener(on_cancel.clone()))
                        .child(
                            DialogFooter::new()
                                .child(
                                    dialog_text("delete-cancel", "Cancel", cx)
                                        .on_click(click_listener(dismiss_click)),
                                )
                                .child(
                                    danger_button("delete-permanently", "Delete", cx)
                                        .on_click(click_listener(confirm_click)),
                                ),
                        ),
                ),
            cx,
        )
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemErrorChoice {
    Stop,
    Skip,
    SkipAll,
    RetryElevated,
}

pub fn open_item_error_dialog(
    window: &mut Window,
    cx: &mut App,
    failure: OperationFailure,
    remaining_count: usize,
    can_elevate: bool,
    on_choice: impl Fn(ItemErrorChoice, &mut Window, &mut App) + 'static,
) {
    let headline = gpui::SharedString::from(format!(
        "{} could not be completed.",
        failure.operation
    ));
    let reason = gpui::SharedString::from(failure.reason);
    let path = failure
        .path
        .map(|path| gpui::SharedString::from(path.to_string_lossy().into_owned()));
    let remaining_label = (remaining_count > 0).then(|| {
        let noun = if remaining_count == 1 { "item" } else { "items" };
        gpui::SharedString::from(format!("{remaining_count} {noun} remaining"))
    });
    let scope_focus = cx.focus_handle();
    let initial_focus = Cell::new(true);
    let callback = Rc::new(on_choice);
    let guard = Rc::new(Cell::new(false));
    let make_handler = |choice: ItemErrorChoice| {
        let callback = callback.clone();
        idempotent_handler(
            guard.clone(),
            Rc::new(move |window: &mut Window, cx: &mut App| -> bool {
                callback(choice, window, cx);
                true
            }),
        )
    };
    let stop = make_handler(ItemErrorChoice::Stop);
    let skip = make_handler(ItemErrorChoice::Skip);
    let skip_all = make_handler(ItemErrorChoice::SkipAll);
    let retry = make_handler(ItemErrorChoice::RetryElevated);

    let on_dismiss = {
        let stop = stop.clone();
        Rc::new(
            move |_: &CancelDialogAction, window: &mut Window, cx: &mut App| {
                if stop(window, cx) {
                    window.close_dialog(cx);
                }
            },
        )
    };
    let on_confirm = {
        let primary = if can_elevate {
            retry.clone()
        } else if remaining_count > 0 {
            skip.clone()
        } else {
            stop.clone()
        };
        Rc::new(
            move |_: &ConfirmDialogAction, window: &mut Window, cx: &mut App| {
                if primary(window, cx) {
                    window.close_dialog(cx);
                }
            },
        )
    };

    let stop_click = close_click(stop);
    let skip_click = close_click(skip);
    let skip_all_click = close_click(skip_all);
    let retry_click = close_click(retry);
    let title = if can_elevate {
        "Permission denied"
    } else {
        "Operation failed"
    };

    window.open_dialog(cx, move |dialog, window, cx| {
        if initial_focus.replace(false) {
            scope_focus.focus(window, cx);
        }
        let tokens = crate::theme::semantic_tokens(cx);
        let headline = headline.clone();
        let reason = reason.clone();
        let path = path.clone();
        let remaining_label = remaining_label.clone();
        let stop_click = stop_click.clone();
        let skip_click = skip_click.clone();
        let skip_all_click = skip_all_click.clone();
        let retry_click = retry_click.clone();
        dialog_surface(
            dialog
                .keyboard(false)
                .overlay_closable(false)
                .title(dialog_title(title, cx))
                .child(
                    div()
                        .id("item-error-dialog-content")
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(tokens.spacing.md)
                        .track_focus(&scope_focus)
                        .key_context(DIALOG_CONTEXT)
                        .on_action(action_listener(on_confirm.clone()))
                        .on_action(action_listener(on_dismiss.clone()))
                        .child(
                            div()
                                .min_w_0()
                                .whitespace_normal()
                                .text_size(tokens.typography.md.size)
                                .child(headline),
                        )
                        .child(banner("item-error-reason", MessageKind::Error, reason, cx))
                        .when_some(path, |body, path| {
                            body.child(dialog_path_box(path, cx))
                        })
                        .when_some(remaining_label, |body, label| {
                            body.child(
                                div()
                                    .text_size(tokens.typography.sm.size)
                                    .text_color(tokens.colors.muted_foreground)
                                    .child(label),
                            )
                        }),
                )
                .footer(
                    div()
                        .id("item-error-dialog-footer")
                        .key_context(DIALOG_CONTEXT)
                        .on_action(action_listener(on_confirm.clone()))
                        .on_action(action_listener(on_dismiss.clone()))
                        .child(
                            DialogFooter::new()
                                .flex_wrap()
                                .child(
                                    dialog_text(
                                        "item-error-stop",
                                        if remaining_count > 0 { "Stop" } else { "Close" },
                                        cx,
                                    )
                                    .on_click(click_listener(stop_click)),
                                )
                                .when(remaining_count > 0, |footer| {
                                    footer.child(
                                        dialog_text("item-error-skip-all", "Skip all", cx)
                                            .on_click(click_listener(skip_all_click)),
                                    )
                                })
                                .when(remaining_count > 0 && can_elevate, |footer| {
                                    footer.child(
                                        dialog_text("item-error-skip", "Skip", cx)
                                            .on_click(click_listener(skip_click.clone())),
                                    )
                                })
                                .when(remaining_count > 0 && !can_elevate, |footer| {
                                    footer.child(
                                        filled_button("item-error-skip", "Skip", cx)
                                            .on_click(click_listener(skip_click)),
                                    )
                                })
                                .when(can_elevate, |footer| {
                                    footer.child(
                                        filled_button(
                                            "item-error-retry-elevated",
                                            "Retry as admin",
                                            cx,
                                        )
                                        .on_click(click_listener(retry_click)),
                                    )
                                }),
                        ),
                ),
            cx,
        )
    });
}

pub fn open_error_dialog(window: &mut Window, cx: &mut App, failure: OperationFailure) {
    let headline = gpui::SharedString::from(format!(
        "{} could not be completed.",
        failure.operation
    ));
    let reason = gpui::SharedString::from(failure.reason);
    let path = failure
        .path
        .map(|path| gpui::SharedString::from(path.to_string_lossy().into_owned()));
    let scope_focus = cx.focus_handle();
    let initial_focus = Cell::new(true);
    let dismiss = idempotent_handler(
        Rc::new(Cell::new(false)),
        Rc::new(move |_: &mut Window, _: &mut App| -> bool { true }),
    );

    let on_dismiss = {
        let dismiss = dismiss.clone();
        Rc::new(
            move |_: &CancelDialogAction, window: &mut Window, cx: &mut App| {
                if dismiss(window, cx) {
                    window.close_dialog(cx);
                }
            },
        )
    };
    let on_confirm = {
        let dismiss = dismiss.clone();
        Rc::new(
            move |_: &ConfirmDialogAction, window: &mut Window, cx: &mut App| {
                if dismiss(window, cx) {
                    window.close_dialog(cx);
                }
            },
        )
    };

    let close_click = close_click(dismiss);

    window.open_dialog(cx, move |dialog, window, cx| {
        if initial_focus.replace(false) {
            scope_focus.focus(window, cx);
        }
        let tokens = crate::theme::semantic_tokens(cx);
        let close_click = close_click.clone();
        let headline = headline.clone();
        let reason = reason.clone();
        let path = path.clone();
        dialog_surface(
            dialog
                .keyboard(false)
                .title(dialog_title("Operation failed", cx))
                .child(
                    div()
                        .id("error-dialog-content")
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(tokens.spacing.md)
                        .track_focus(&scope_focus)
                        .key_context(DIALOG_CONTEXT)
                        .on_action(action_listener(on_confirm.clone()))
                        .on_action(action_listener(on_dismiss.clone()))
                        .child(
                            div()
                                .min_w_0()
                                .whitespace_normal()
                                .text_size(tokens.typography.md.size)
                                .child(headline),
                        )
                        .child(banner("error-dialog-reason", MessageKind::Error, reason, cx))
                        .when_some(path, |body, path| {
                            body.child(dialog_path_box(path, cx))
                        }),
                )
                .footer(
                    div()
                        .id("error-dialog-footer")
                        .key_context(DIALOG_CONTEXT)
                        .on_action(action_listener(on_confirm.clone()))
                        .on_action(action_listener(on_dismiss.clone()))
                        .child(
                            DialogFooter::new().child(
                                filled_button("error-close", "Close", cx)
                                    .on_click(click_listener(close_click)),
                            ),
                        ),
                ),
            cx,
        )
    });
}

#[derive(Clone)]
pub struct ProgressPanel {
    state: Arc<Mutex<ProgressState>>,
    cancel: CancelHandle,
    cached: ProgressState,
    path_text: gpui::SharedString,
    counter_text: gpui::SharedString,
    label_text: gpui::SharedString,
    state_label: &'static str,
    percent: f32,
    is_terminal: bool,
    failure_text: Option<gpui::SharedString>,
}

impl ProgressPanel {
    pub fn new(
        state: Arc<Mutex<ProgressState>>,
        canceller: Arc<dyn CancelOperation>,
        id: OperationId,
    ) -> Self {
        let mut panel = Self {
            state,
            cancel: canceller.cancel_handle(id),
            cached: ProgressState::default(),
            path_text: gpui::SharedString::default(),
            counter_text: gpui::SharedString::default(),
            label_text: gpui::SharedString::default(),
            state_label: ProgressState::default().state_label(),
            percent: 0.,
            is_terminal: false,
            failure_text: None,
        };
        panel.sync();
        panel
    }

    pub fn snapshot(&self) -> ProgressState {
        progress_lock(&self.state).clone()
    }

    pub fn sync(&mut self) {
        let snapshot = self.snapshot();
        if snapshot == self.cached {
            return;
        }
        self.path_text = gpui::SharedString::from(
            snapshot
                .path
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );
        self.counter_text = gpui::SharedString::from(format!(
            "{} / {}",
            snapshot.done, snapshot.total
        ));
        self.label_text = gpui::SharedString::from(format!(
            "{} of {} · {}",
            snapshot.done,
            snapshot.total,
            snapshot.state_label()
        ));
        self.state_label = snapshot.state_label();
        self.percent = snapshot.percent();
        self.is_terminal = snapshot.is_terminal();
        self.failure_text = snapshot
            .failure
            .as_ref()
            .map(|failure| gpui::SharedString::from(failure.to_string()));
        self.cached = snapshot;
    }
}

impl Render for ProgressPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = crate::theme::semantic_tokens(cx);
        let cancel = self.cancel.clone();
        let state = self.state.clone();
        let panel = cx.entity().downgrade();
        div()
            .id("operation-progress-panel")
            .flex()
            .flex_col()
            .gap(tokens.spacing.sm)
            .p(tokens.spacing.md)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(tokens.spacing.md)
                    .child(div().min_w_0().truncate().child(self.path_text.clone()))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(tokens.typography.xs.size)
                            .text_color(tokens.colors.muted_foreground)
                            .child(self.counter_text.clone()),
                    ),
            )
            .child(
                Progress::new("operation-progress")
                    .value(self.percent)
                    .accessibility_label(self.label_text.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(tokens.spacing.md)
                    .child(
                        div()
                            .text_size(tokens.typography.xs.size)
                            .text_color(tokens.colors.muted_foreground)
                            .child(self.state_label),
                    )
                    .when(!self.is_terminal, |row| {
                        row.child(Button::new("cancel-operation").label("Cancel").on_click(
                            move |_, _, cx| {
                                request_cancel(&cancel);
                                progress_lock(&state).cancel();
                                let _ = panel.update(cx, |panel, cx| {
                                    panel.sync();
                                    cx.notify();
                                });
                            },
                        ))
                    }),
            )
            .when_some(self.failure_text.clone(), |this, failure| {
                this.child(banner("operation-error", MessageKind::Error, failure, cx))
            })
    }
}

type Validator = Rc<dyn Fn(&Path) -> Result<(), OperationFailure>>;
type BatchValidator = Rc<dyn Fn(&[(PathBuf, PathBuf)]) -> Result<(), OperationFailure>>;
type NameCancel = Rc<dyn Fn(&mut Window, &mut App)>;

static NEXT_NAME_DIALOG_TOKEN: AtomicU64 = AtomicU64::new(1);

/// Identifies one name dialog's commit generation.
///
/// Pass it to the token-aware constructors' `on_commit` callback and compare it
/// with the current `NameDialog::token()` inside deferred work before enqueuing
/// an operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct NameDialogToken(u64);

impl NameDialogToken {
    pub fn as_u64(self) -> u64 {
        self.0
    }

    pub(crate) fn next() -> Self {
        Self(NEXT_NAME_DIALOG_TOKEN.fetch_add(1, Ordering::Relaxed))
    }
}

type TokenNameCommitHandler = Rc<dyn Fn(NameDialogToken, PathBuf, &mut Window, &mut App)>;
type BatchTokenCommitHandler =
    Rc<dyn Fn(NameDialogToken, Vec<(PathBuf, PathBuf)>, &mut Window, &mut App)>;

#[derive(Clone)]
enum NameDialogCommit {
    WithToken(TokenNameCommitHandler),
    BatchWithToken(BatchTokenCommitHandler),
}

impl NameDialogCommit {
    fn invoke_path(
        &self,
        token: NameDialogToken,
        path: PathBuf,
        window: &mut Window,
        cx: &mut App,
    ) {
        match self {
            Self::WithToken(callback) => callback(token, path, window, cx),
            Self::BatchWithToken(_) => {}
        }
    }

    fn invoke_batch(
        &self,
        token: NameDialogToken,
        replacements: Vec<(PathBuf, PathBuf)>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Self::BatchWithToken(callback) = self {
            callback(token, replacements, window, cx);
        }
    }
}

enum NameDialogState {
    Single {
        rename: InlineRenameState,
        resolved: bool,
    },
    Batch {
        rename: BatchRenameState,
        resolved: bool,
    },
}

impl NameDialogState {
    fn resolved(&self) -> bool {
        match self {
            Self::Single { resolved, .. } | Self::Batch { resolved, .. } => *resolved,
        }
    }

    fn set_resolved(&mut self) {
        match self {
            Self::Single { resolved, .. } | Self::Batch { resolved, .. } => *resolved = true,
        }
    }

    fn fail(&mut self, reason: impl Into<String>) {
        let reason = reason.into();
        match self {
            Self::Single { rename, .. } => rename.fail(reason),
            Self::Batch { rename, .. } => rename.fail(reason),
        }
    }

    fn cancel(&mut self) {
        match self {
            Self::Single { rename, .. } => rename.cancel(),
            Self::Batch { rename, .. } => rename.cancel(),
        }
    }

    fn error(&self) -> Option<String> {
        match self {
            Self::Single { rename, .. } => rename.error.clone(),
            Self::Batch { rename, .. } => rename.error.clone(),
        }
    }
}

#[derive(Clone)]
enum NameValidator {
    Single(Validator),
    Batch(BatchValidator),
}

impl NameValidator {
    fn validate_path(&self, path: &Path) -> Result<(), OperationFailure> {
        match self {
            Self::Single(validate) => validate(path),
            Self::Batch(_) => Ok(()),
        }
    }

    fn validate_batch(&self, replacements: &[(PathBuf, PathBuf)]) -> Result<(), OperationFailure> {
        match self {
            Self::Batch(validate) => validate(replacements),
            Self::Single(_) => Ok(()),
        }
    }
}

enum NameConfirmOutcome {
    Cancel,
    ValidatePath(PathBuf),
    ValidateBatch(Vec<(PathBuf, PathBuf)>),
    Invalid,
}

/// A modal name-entry dialog backed by `gpui_component`'s real dialog layer.
pub struct NameDialog {
    state: Entity<NameDialogState>,
    token: NameDialogToken,
    _subscription: Option<Subscription>,
}

impl NameDialog {
    /// Batch rename dialog for multiple selected entries. Extensions are kept
    /// per item; the pattern may use `{name}` and `{n}`.
    pub fn new_batch_with_token(
        items: Vec<(PathBuf, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
        validate: impl Fn(&[(PathBuf, PathBuf)]) -> Result<(), OperationFailure> + 'static,
        on_commit: impl Fn(NameDialogToken, Vec<(PathBuf, PathBuf)>, &mut Window, &mut App) + 'static,
        on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        let count = items.len();
        let title = SharedString::from(format!("Rename {count} items"));
        Self::batch_build(
            BatchRenameState::new(items),
            title,
            window,
            cx,
            validate,
            on_commit,
            on_cancel,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn batch_build(
        rename: BatchRenameState,
        title: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
        validate: impl Fn(&[(PathBuf, PathBuf)]) -> Result<(), OperationFailure> + 'static,
        on_commit: impl Fn(NameDialogToken, Vec<(PathBuf, PathBuf)>, &mut Window, &mut App) + 'static,
        on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self::build(
            NameDialogState::Batch {
                rename,
                resolved: false,
            },
            title,
            "Pattern",
            "New name ({name}, {n})",
            Some("Use {name} for the original name and {n} for a number. Extensions are kept."),
            window,
            cx,
            NameValidator::Batch(Rc::new(validate)),
            NameDialogCommit::BatchWithToken(Rc::new(on_commit)),
            Rc::new(on_cancel),
        )
    }

    /// Create dialog for a file copied from a template, prefilled with the
    /// template's name and titled for a file rather than a folder.
    pub fn new_create_from_template(
        parent: PathBuf,
        template_name: OsString,
        window: &mut Window,
        cx: &mut Context<Self>,
        validate: impl Fn(&Path) -> Result<(), OperationFailure> + 'static,
        on_commit: impl Fn(NameDialogToken, PathBuf, &mut Window, &mut App) + 'static,
        on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self::build(
            NameDialogState::Single {
                rename: InlineRenameState::new_create_named(parent, template_name),
                resolved: false,
            },
            SharedString::new_static("New file"),
            "Name",
            "File name",
            None,
            window,
            cx,
            NameValidator::Single(Rc::new(validate)),
            NameDialogCommit::WithToken(Rc::new(on_commit)),
            Rc::new(on_cancel),
        )
    }

    pub fn token(&self) -> NameDialogToken {
        self.token
    }

    pub fn snapshot(&self, cx: &App) -> InlineRenameState {
        match &*self.state.read(cx) {
            NameDialogState::Single { rename, .. } => rename.clone(),
            NameDialogState::Batch { .. } => InlineRenameState::default(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        mode: NameDialogState,
        title: SharedString,
        label: &'static str,
        placeholder: &'static str,
        helper: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
        validate: NameValidator,
        commit: NameDialogCommit,
        on_cancel: NameCancel,
    ) -> Self {
        let token = NameDialogToken::next();
        let (initial_text, initial_selection) = match &mode {
            NameDialogState::Single { rename, .. } => {
                (rename.value.clone(), rename.initial_selection())
            }
            NameDialogState::Batch { rename, .. } => {
                (rename.pattern.clone(), Some(0..rename.pattern.len()))
            }
        };
        let state = cx.new(|_| mode);
        let input = cx.new(|cx| {
            let mut input = InputState::new(window, cx)
                .default_value(initial_text)
                .placeholder(placeholder);
            if let Some(range) = initial_selection {
                input.set_selected_range(range, cx);
            }
            input
        });
        let subscription = cx.subscribe(&input, {
            let state = state.clone();
            move |_: &mut Self, input, event: &InputEvent, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let typed = input.read(cx).value().to_string();
                state.update(cx, |current, cx| {
                    if let NameDialogState::Batch { rename, resolved } = current {
                        *resolved = false;
                        rename.set_pattern(typed);
                        cx.notify();
                    }
                });
                cx.notify();
            }
        });
        let focus_handle = cx.focus_handle();
        let initial_focus = Rc::new(Cell::new(true));
        let pending: Rc<Cell<Option<NameDialogToken>>> = Rc::new(Cell::new(None));

        let confirm = idempotent_handler(Rc::new(Cell::new(false)), {
            let state = state.clone();
            let input = input.clone();
            let validate = validate.clone();
            let commit = commit.clone();
            let on_cancel = on_cancel.clone();
            let pending = pending.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| -> bool {
                let typed = input.read(cx).value().to_string();
                let outcome = state.update(cx, |current, cx| {
                    if current.resolved() {
                        return NameConfirmOutcome::Invalid;
                    }
                    match current {
                        NameDialogState::Single { rename, .. } => {
                            rename.set_value(typed);
                            match rename.confirm() {
                                Some(RenameCommit::Unchanged(_)) => NameConfirmOutcome::Cancel,
                                Some(
                                    RenameCommit::Create(path)
                                    | RenameCommit::Replacement { to: path, .. },
                                ) => NameConfirmOutcome::ValidatePath(path),
                                None => {
                                    cx.notify();
                                    NameConfirmOutcome::Invalid
                                }
                            }
                        }
                        NameDialogState::Batch { rename, .. } => {
                            rename.set_pattern(typed);
                            match rename.commit() {
                                Some(BatchRenameCommit::Unchanged) => NameConfirmOutcome::Cancel,
                                Some(BatchRenameCommit::Replacements(replacements)) => {
                                    NameConfirmOutcome::ValidateBatch(replacements)
                                }
                                None => {
                                    cx.notify();
                                    NameConfirmOutcome::Invalid
                                }
                            }
                        }
                    }
                });

                match outcome {
                    NameConfirmOutcome::Cancel => {
                        pending.set(None);
                        let handle = window.window_handle();
                        let on_cancel = on_cancel.clone();
                        cx.defer(move |app| {
                            let _ = handle.update(app, |_, window, app| on_cancel(window, app));
                        });
                        true
                    }
                    NameConfirmOutcome::ValidatePath(path) => match validate.validate_path(&path) {
                        Ok(()) => {
                            state.update(cx, |current, _| current.set_resolved());
                            pending.set(Some(token));
                            let handle = window.window_handle();
                            let commit = commit.clone();
                            let pending = pending.clone();
                            cx.defer(move |app| {
                                if pending.get() != Some(token) {
                                    return;
                                }
                                pending.set(None);
                                let _ = handle.update(app, |_, window, app| {
                                    commit.invoke_path(token, path, window, app);
                                });
                            });
                            true
                        }
                        Err(failure) => {
                            state.update(cx, |current, cx| {
                                current.fail(failure.reason);
                                cx.notify();
                            });
                            false
                        }
                    },
                    NameConfirmOutcome::ValidateBatch(replacements) => {
                        match validate.validate_batch(&replacements) {
                            Ok(()) => {
                                state.update(cx, |current, _| current.set_resolved());
                                pending.set(Some(token));
                                let handle = window.window_handle();
                                let commit = commit.clone();
                                let pending = pending.clone();
                                cx.defer(move |app| {
                                    if pending.get() != Some(token) {
                                        return;
                                    }
                                    pending.set(None);
                                    let _ = handle.update(app, |_, window, app| {
                                        commit.invoke_batch(token, replacements, window, app);
                                    });
                                });
                                true
                            }
                            Err(failure) => {
                                state.update(cx, |current, cx| {
                                    current.fail(failure.reason);
                                    cx.notify();
                                });
                                false
                            }
                        }
                    }
                    NameConfirmOutcome::Invalid => false,
                }
            })
        });

        let dismiss = idempotent_handler(Rc::new(Cell::new(false)), {
            let state = state.clone();
            let on_cancel = on_cancel.clone();
            let pending = pending.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| -> bool {
                pending.set(None);
                if state.read(cx).resolved() {
                    // A commit is already queued; clearing `pending` above makes
                    // its deferred callback a no-op without a second cancel.
                    return false;
                }
                state.update(cx, |current, cx| {
                    current.cancel();
                    cx.notify();
                });
                let handle = window.window_handle();
                let on_cancel = on_cancel.clone();
                cx.defer(move |app| {
                    let _ = handle.update(app, |_, window, app| on_cancel(window, app));
                });
                true
            })
        });

        let on_confirm = {
            let confirm = confirm.clone();
            Rc::new(
                move |_: &ConfirmDialogAction, window: &mut Window, cx: &mut App| {
                    if confirm(window, cx) {
                        window.close_dialog(cx);
                    }
                },
            )
        };
        let on_cancel_action = {
            let dismiss = dismiss.clone();
            Rc::new(
                move |_: &CancelDialogAction, window: &mut Window, cx: &mut App| {
                    if dismiss(window, cx) {
                        window.close_dialog(cx);
                    }
                },
            )
        };
        let confirm_click = close_click(confirm);
        let cancel_click = close_click(dismiss);
        let state_for_render = state.clone();

        window.open_dialog(cx, move |dialog, window, cx| {
            if initial_focus.replace(false) {
                input.focus_handle(cx).focus(window, cx);
            }
            let tokens = crate::theme::semantic_tokens(cx);
            let (error, batch_view) = {
                let current = state_for_render.read(cx);
                let error = current.error();
                let batch_view = match &*current {
                    NameDialogState::Batch { rename, .. } => Some((
                        rename.preview.clone(),
                        rename.more_label.clone(),
                    )),
                    NameDialogState::Single { .. } => None,
                };
                (error, batch_view)
            };
            let confirm_click = confirm_click.clone();
            let cancel_click = cancel_click.clone();
            dialog_surface(
                dialog
                    .keyboard(false)
                    .overlay_closable(false)
                    .title(dialog_title(title.clone(), cx))
                    .child(
                        div()
                            .id(("name-dialog-content", token.as_u64()))
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(tokens.spacing.sm)
                            .track_focus(&focus_handle)
                            .key_context(DIALOG_CONTEXT)
                            .on_action(action_listener(on_confirm.clone()))
                            .on_action(action_listener(on_cancel_action.clone()))
                            .child(
                                div()
                                    .text_size(tokens.typography.xs.size)
                                    .text_color(tokens.colors.muted_foreground)
                                    .child(label),
                            )
                            .child(Input::new(&input).w_full())
                            .when_some(helper, |this, helper| {
                                this.child(
                                    div()
                                        .text_size(tokens.typography.xs.size)
                                        .text_color(tokens.colors.muted_foreground)
                                        .child(helper),
                                )
                            })
                            .when_some(batch_view, |this, (rows, more_label)| {
                                this.child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(tokens.spacing.xs)
                                        .rounded(tokens.radius.md)
                                        .bg(tokens.colors.muted)
                                        .px(tokens.spacing.md)
                                        .py(tokens.spacing.sm)
                                        .text_size(tokens.typography.sm.size)
                                        .children(rows.iter().map(|row| {
                                            div()
                                                .w_full()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap(tokens.spacing.sm)
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .flex_1()
                                                        .overflow_hidden()
                                                        .text_ellipsis()
                                                        .text_color(if row.changed {
                                                            tokens.colors.foreground
                                                        } else {
                                                            tokens.colors.muted_foreground
                                                        })
                                                        .child(row.from.clone()),
                                                )
                                                .child("→")
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .flex_1()
                                                        .overflow_hidden()
                                                        .text_ellipsis()
                                                        .text_color(if row.changed {
                                                            tokens.colors.foreground
                                                        } else {
                                                            tokens.colors.muted_foreground
                                                        })
                                                        .child(row.to.clone()),
                                                )
                                        }))
                                        .when_some(more_label, |this, label| {
                                            this.child(
                                                div()
                                                    .text_color(tokens.colors.muted_foreground)
                                                    .child(label),
                                            )
                                        }),
                                )
                            })
                            .when_some(error, |this, error| {
                                this.child(banner(
                                    ("name-dialog-error", token.as_u64()),
                                    MessageKind::Error,
                                    error,
                                    cx,
                                ))
                            })
                            .focus_trap(("name-dialog-focus", token.as_u64()), &focus_handle),
                    )
                    .footer(
                        div()
                            .id(("name-dialog-footer", token.as_u64()))
                            .key_context(DIALOG_CONTEXT)
                            .on_action(action_listener(on_confirm.clone()))
                            .on_action(action_listener(on_cancel_action.clone()))
                            .child(
                                DialogFooter::new()
                                    .child(
                                        dialog_text("name-dialog-cancel", "Cancel", cx)
                                            .on_click(click_listener(cancel_click)),
                                    )
                                    .child(
                                        filled_button("name-dialog-ok", "OK", cx)
                                            .on_click(click_listener(confirm_click)),
                                    ),
                            ),
                    ),
                cx,
            )
        });

        Self {
            state,
            token,
            _subscription: Some(subscription),
        }
    }
}

impl Render for NameDialog {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // The visible UI lives in gpui-component's dialog layer. This entity is
        // the retained lifecycle/token handle for the caller.
        div().id("name-dialog-anchor")
    }
}

/// Minimal GPUI-kit confirmation modal shared by permissions and other
/// elevated actions.
pub fn open_confirm_dialog(
    window: &mut Window,
    cx: &mut App,
    title: SharedString,
    message: SharedString,
    confirm_label: SharedString,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
) {
    let scope_focus = cx.focus_handle();
    let initial_focus = Cell::new(true);
    let confirm_callback: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(on_confirm);
    let cancel_callback: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(on_cancel);
    let confirm = idempotent_handler(
        Rc::new(Cell::new(false)),
        Rc::new(move |window: &mut Window, cx: &mut App| {
            confirm_callback(window, cx);
            true
        }),
    );
    let dismiss = idempotent_handler(
        Rc::new(Cell::new(false)),
        Rc::new(move |window: &mut Window, cx: &mut App| {
            cancel_callback(window, cx);
            true
        }),
    );
    let on_confirm_action = {
        let confirm = confirm.clone();
        Rc::new(move |_: &ConfirmDialogAction, window: &mut Window, cx: &mut App| {
            if confirm(window, cx) {
                window.close_dialog(cx);
            }
        })
    };
    let on_cancel_action = {
        let dismiss = dismiss.clone();
        Rc::new(move |_: &CancelDialogAction, window: &mut Window, cx: &mut App| {
            if dismiss(window, cx) {
                window.close_dialog(cx);
            }
        })
    };
    let confirm_click = close_click(confirm);
    let dismiss_click = close_click(dismiss);
    let title_for_render = title.clone();
    let message_for_render = message.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        if initial_focus.replace(false) {
            scope_focus.focus(window, cx);
        }
        let tokens = crate::theme::semantic_tokens(cx);
        let title = title_for_render.clone();
        let message = message_for_render.clone();
        let confirm_label = confirm_label.clone();
        let confirm_click = confirm_click.clone();
        let dismiss_click = dismiss_click.clone();
        dialog_surface(
            dialog
                .keyboard(false)
                .overlay_closable(false)
                .title(dialog_title(title, cx))
                .child(
                    div()
                        .id("confirm-dialog-content")
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(tokens.spacing.md)
                        .track_focus(&scope_focus)
                        .key_context(DIALOG_CONTEXT)
                        .on_action(action_listener(on_confirm_action.clone()))
                        .on_action(action_listener(on_cancel_action.clone()))
                        .child(
                            div()
                                .min_w_0()
                                .whitespace_normal()
                                .text_size(tokens.typography.md.size)
                                .child(message),
                        ),
                )
                .footer(
                    div()
                        .id("confirm-dialog-footer")
                        .key_context(DIALOG_CONTEXT)
                        .on_action(action_listener(on_confirm_action.clone()))
                        .on_action(action_listener(on_cancel_action.clone()))
                        .child(
                            DialogFooter::new()
                                .child(
                                    dialog_text("confirm-dialog-cancel", "Cancel", cx)
                                        .on_click(click_listener(dismiss_click)),
                                )
                                .child(
                                    filled_button("confirm-dialog-ok", confirm_label, cx)
                                        .on_click(click_listener(confirm_click)),
                                ),
                        ),
                ),
            cx,
        )
    });
}

/// One-button informational modal for permission failures.
pub fn open_alert_dialog(
    window: &mut Window,
    cx: &mut App,
    title: SharedString,
    message: SharedString,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) {
    let scope_focus = cx.focus_handle();
    let initial_focus = Cell::new(true);
    let close_callback: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(on_close);
    let close = idempotent_handler(
        Rc::new(Cell::new(false)),
        Rc::new(move |window: &mut Window, cx: &mut App| {
            close_callback(window, cx);
            true
        }),
    );
    let on_confirm = {
        let close = close.clone();
        Rc::new(move |_: &ConfirmDialogAction, window: &mut Window, cx: &mut App| {
            if close(window, cx) {
                window.close_dialog(cx);
            }
        })
    };
    let on_cancel = {
        let close = close.clone();
        Rc::new(move |_: &CancelDialogAction, window: &mut Window, cx: &mut App| {
            if close(window, cx) {
                window.close_dialog(cx);
            }
        })
    };
    let close_click = close_click(close);
    window.open_dialog(cx, move |dialog, window, cx| {
        if initial_focus.replace(false) {
            scope_focus.focus(window, cx);
        }
        let tokens = crate::theme::semantic_tokens(cx);
        let title = title.clone();
        let message = message.clone();
        let close_click = close_click.clone();
        dialog_surface(
            dialog
                .keyboard(false)
                .overlay_closable(false)
                .title(dialog_title(title, cx))
                .child(
                    div()
                        .id("alert-dialog-content")
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(tokens.spacing.md)
                        .track_focus(&scope_focus)
                        .key_context(DIALOG_CONTEXT)
                        .on_action(action_listener(on_confirm.clone()))
                        .on_action(action_listener(on_cancel.clone()))
                        .child(
                            div()
                                .min_w_0()
                                .whitespace_normal()
                                .text_size(tokens.typography.md.size)
                                .child(message),
                        ),
                )
                .footer(
                    div()
                        .id("alert-dialog-footer")
                        .key_context(DIALOG_CONTEXT)
                        .on_action(action_listener(on_confirm.clone()))
                        .on_action(action_listener(on_cancel.clone()))
                        .child(
                            DialogFooter::new().child(
                                filled_button("alert-dialog-ok", "OK", cx)
                                    .on_click(click_listener(close_click)),
                            ),
                        ),
                ),
            cx,
        )
    });
}

/// Ownership editor: two compact inputs prefilled with the current names.
pub fn open_ownership_dialog(
    window: &mut Window,
    cx: &mut App,
    current_user: SharedString,
    current_group: SharedString,
    on_confirm: impl Fn(SharedString, SharedString, &mut Window, &mut App) + 'static,
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
) {
    let scope_focus = cx.focus_handle();
    let initial_focus = Cell::new(true);
    let user_input = cx.new(|cx| {
        let mut state = InputState::new(window, cx).placeholder("User name or ID");
        state.set_value(current_user.to_string(), window, cx);
        state
    });
    let group_input = cx.new(|cx| {
        let mut state = InputState::new(window, cx).placeholder("Group name or ID");
        state.set_value(current_group.to_string(), window, cx);
        state
    });
    let confirm_callback = Rc::new(on_confirm);
    let cancel_callback: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(on_cancel);
    let confirm = idempotent_handler(
        Rc::new(Cell::new(false)),
        {
            let user_input = user_input.clone();
            let group_input = group_input.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                let user = user_input.read(cx).value().trim().to_string();
                let group = group_input.read(cx).value().trim().to_string();
                confirm_callback(SharedString::from(user), SharedString::from(group), window, cx);
                true
            })
        },
    );
    let dismiss = idempotent_handler(
        Rc::new(Cell::new(false)),
        Rc::new(move |window: &mut Window, cx: &mut App| {
            cancel_callback(window, cx);
            true
        }),
    );
    let on_confirm_action = {
        let confirm = confirm.clone();
        Rc::new(move |_: &ConfirmDialogAction, window: &mut Window, cx: &mut App| {
            if confirm(window, cx) {
                window.close_dialog(cx);
            }
        })
    };
    let on_cancel_action = {
        let dismiss = dismiss.clone();
        Rc::new(move |_: &CancelDialogAction, window: &mut Window, cx: &mut App| {
            if dismiss(window, cx) {
                window.close_dialog(cx);
            }
        })
    };
    let confirm_click = close_click(confirm);
    let cancel_click = close_click(dismiss);
    window.open_dialog(cx, move |dialog, window, cx| {
        if initial_focus.replace(false) {
            user_input.focus_handle(cx).focus(window, cx);
        }
        let tokens = crate::theme::semantic_tokens(cx);
        let confirm_click = confirm_click.clone();
        let cancel_click = cancel_click.clone();
        dialog_surface(
            dialog
                .keyboard(false)
                .overlay_closable(false)
                .title(dialog_title("Change ownership", cx))
                .child(
                    div()
                        .id("ownership-dialog-content")
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(tokens.spacing.sm)
                        .track_focus(&scope_focus)
                        .key_context(DIALOG_CONTEXT)
                        .on_action(action_listener(on_confirm_action.clone()))
                        .on_action(action_listener(on_cancel_action.clone()))
                        .child(div().text_size(tokens.typography.xs.size).text_color(tokens.colors.muted_foreground).child("User"))
                        .child(Input::new(&user_input).w_full())
                        .child(div().text_size(tokens.typography.xs.size).text_color(tokens.colors.muted_foreground).child("Group"))
                        .child(Input::new(&group_input).w_full()),
                )
                .footer(
                    div()
                        .id("ownership-dialog-footer")
                        .key_context(DIALOG_CONTEXT)
                        .on_action(action_listener(on_confirm_action.clone()))
                        .on_action(action_listener(on_cancel_action.clone()))
                        .child(
                            DialogFooter::new()
                                .child(
                                    dialog_text("ownership-cancel", "Cancel", cx)
                                        .on_click(click_listener(cancel_click)),
                                )
                                .child(
                                    filled_button("ownership-ok", "Continue", cx)
                                        .on_click(click_listener(confirm_click)),
                                ),
                        ),
                ),
            cx,
        )
    });
}
