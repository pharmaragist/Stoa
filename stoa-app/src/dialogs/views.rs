use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Action, App, AppContext as _, ClickEvent, Context, Entity, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Window, div,
};
use gpui_component::ActiveTheme as _;
use gpui_component::FocusTrapElement as _;
use gpui_component::WindowExt as _;
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::dialog::DialogFooter;
use gpui_component::input::{Input, InputState};
use gpui_component::progress::Progress;
use stoa_core::api::{CancelHandle, Conflict, Operation};

use crate::actions::{
    ApplyToAll, Cancel as CancelDialogAction, CancelOperation as CancelOperationAction,
    Confirm as ConfirmDialogAction, OverwriteConflict, RenameConflict, SkipConflict,
};
use crate::dialogs::actions::DIALOG_CONTEXT;
use crate::dialogs::cancel::{CancelOperation, OperationId, request_cancel};
use crate::dialogs::state::{
    ConflictAction, ConflictChoiceState, ConflictDecision, DeleteConfirmation, InlineRenameState,
    OperationFailure, ProgressState, RenameCommit,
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
        let current = state.read(cx).current().cloned();
        let error = state.read(cx).error.clone();
        let apply_to_all = state.read(cx).apply_to_all;
        let action = state.read(cx).action;
        let select_skip = state.clone();
        let select_overwrite = state.clone();
        let select_rename = state.clone();
        let toggle_all = state.clone();
        let confirm_click = confirm_click.clone();
        let dismiss_click = dismiss_click.clone();
        dialog
            .keyboard(false)
            .overlay_closable(false)
            .title("File conflict")
            .child(
                div()
                    .id("conflict-dialog-content")
                    .track_focus(&scope_focus)
                    .key_context(DIALOG_CONTEXT)
                    .on_action(action_listener(on_confirm.clone()))
                    .on_action(action_listener(on_cancel.clone()))
                    .on_action(action_listener(on_cancel_operation.clone()))
                    .on_action(action_listener(on_skip.clone()))
                    .on_action(action_listener(on_overwrite.clone()))
                    .on_action(action_listener(on_rename.clone()))
                    .on_action(action_listener(on_apply_to_all.clone()))
                    .child(div().child(match current {
                        Some(conflict) => {
                            format!("{}: {:?}", conflict.path.to_string_lossy(), conflict.reason)
                        }
                        None => "No remaining conflicts".to_owned(),
                    }))
                    .child(Input::new(&input))
                    .when_some(error, |this, error| {
                        this.child(div().text_color(cx.theme().danger).child(error))
                    })
                    .child(
                        Checkbox::new("conflict-apply-to-all")
                            .label("Apply to all")
                            .checked(apply_to_all)
                            .on_click(move |checked, _, cx| {
                                toggle_all
                                    .update(cx, |current, _| current.set_apply_to_all(*checked));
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
                            .child(
                                Button::new("conflict-skip")
                                    .label("Skip")
                                    .when(action == ConflictAction::Skip, |button| {
                                        button.with_variant(ButtonVariant::Primary)
                                    })
                                    .on_click(move |_, _, cx| {
                                        select_skip.update(cx, |current, _| {
                                            current.set_action(ConflictAction::Skip)
                                        });
                                    }),
                            )
                            .child(
                                Button::new("conflict-overwrite")
                                    .label("Overwrite")
                                    .when(action == ConflictAction::Overwrite, |button| {
                                        button.with_variant(ButtonVariant::Primary)
                                    })
                                    .on_click(move |_, _, cx| {
                                        select_overwrite.update(cx, |current, _| {
                                            current.set_action(ConflictAction::Overwrite)
                                        });
                                    }),
                            )
                            .child(
                                Button::new("conflict-rename")
                                    .label("Rename")
                                    .when(action == ConflictAction::Rename, |button| {
                                        button.with_variant(ButtonVariant::Primary)
                                    })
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
                                Button::new("conflict-apply")
                                    .label("Apply")
                                    .with_variant(ButtonVariant::Primary)
                                    .on_click(click_listener(confirm_click)),
                            )
                            .child(
                                Button::new("conflict-cancel")
                                    .label("Cancel")
                                    .on_click(click_listener(dismiss_click)),
                            ),
                    ),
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
        let (count, lines) = {
            let confirmation = state.read(cx);
            (
                confirmation.paths.len(),
                confirmation
                    .paths
                    .iter()
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect::<Vec<_>>(),
            )
        };
        let confirm_click = confirm_click.clone();
        let dismiss_click = dismiss_click.clone();
        dialog
            .keyboard(false)
            .overlay_closable(false)
            .title("Delete permanently?")
            .child(
                div()
                    .id("delete-confirmation-content")
                    .track_focus(&scope_focus)
                    .key_context(DIALOG_CONTEXT)
                    .on_action(action_listener(on_confirm.clone()))
                    .on_action(action_listener(on_cancel.clone()))
                    .child(format!("Permanently delete {count} item(s):"))
                    .children(lines.into_iter().map(|line| div().child(line))),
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
                                Button::new("delete-permanently")
                                    .label("Delete")
                                    .with_variant(ButtonVariant::Danger)
                                    .on_click(click_listener(confirm_click)),
                            )
                            .child(
                                Button::new("delete-cancel")
                                    .label("Cancel")
                                    .on_click(click_listener(dismiss_click)),
                            ),
                    ),
            )
    });
}

pub fn open_error_dialog(window: &mut Window, cx: &mut App, failure: OperationFailure) {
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
        let close_click = close_click.clone();
        dialog
            .keyboard(false)
            .title("Operation failed")
            .child(
                div()
                    .id("error-dialog-content")
                    .track_focus(&scope_focus)
                    .key_context(DIALOG_CONTEXT)
                    .on_action(action_listener(on_confirm.clone()))
                    .on_action(action_listener(on_dismiss.clone()))
                    .child(failure.to_string()),
            )
            .footer(
                div()
                    .id("error-dialog-footer")
                    .key_context(DIALOG_CONTEXT)
                    .on_action(action_listener(on_confirm.clone()))
                    .on_action(action_listener(on_dismiss.clone()))
                    .child(
                        DialogFooter::new().child(
                            Button::new("error-close")
                                .label("Close")
                                .on_click(click_listener(close_click)),
                        ),
                    ),
            )
    });
}

#[derive(Clone)]
pub struct ProgressPanel {
    state: Arc<Mutex<ProgressState>>,
    cancel: CancelHandle,
}

impl ProgressPanel {
    pub fn new(
        state: Arc<Mutex<ProgressState>>,
        canceller: Arc<dyn CancelOperation>,
        id: OperationId,
    ) -> Self {
        Self {
            state,
            cancel: canceller.cancel_handle(id),
        }
    }

    pub fn snapshot(&self) -> ProgressState {
        progress_lock(&self.state).clone()
    }
}

impl Render for ProgressPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.snapshot();
        let path = snapshot
            .path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        let label = format!(
            "{} of {} · {}",
            snapshot.done,
            snapshot.total,
            snapshot.state_label()
        );
        let cancel = self.cancel.clone();
        let state = self.state.clone();
        div()
            .id("operation-progress-panel")
            .child(path)
            .child(format!("{} / {}", snapshot.done, snapshot.total))
            .child(
                Progress::new("operation-progress")
                    .value(snapshot.percent())
                    .accessibility_label(label),
            )
            .when(!snapshot.is_terminal(), |this| {
                this.child(Button::new("cancel-operation").label("Cancel").on_click(
                    move |_, window, _cx| {
                        request_cancel(&cancel);
                        progress_lock(&state).cancel();
                        window.refresh();
                    },
                ))
            })
            .when_some(snapshot.failure.clone(), |this, failure| {
                this.child(
                    div()
                        .text_color(cx.theme().danger)
                        .child(failure.to_string()),
                )
            })
    }
}

type Validator = Rc<dyn Fn(&Path) -> Result<(), OperationFailure>>;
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

    fn next() -> Self {
        Self(NEXT_NAME_DIALOG_TOKEN.fetch_add(1, Ordering::Relaxed))
    }
}

type NameCommitHandler = Rc<dyn Fn(PathBuf, &mut Window, &mut App)>;
type TokenNameCommitHandler = Rc<dyn Fn(NameDialogToken, PathBuf, &mut Window, &mut App)>;

#[derive(Clone)]
enum NameDialogCommit {
    Plain(NameCommitHandler),
    WithToken(TokenNameCommitHandler),
}

impl NameDialogCommit {
    fn invoke(&self, token: NameDialogToken, path: PathBuf, window: &mut Window, cx: &mut App) {
        match self {
            Self::Plain(callback) => callback(path, window, cx),
            Self::WithToken(callback) => callback(token, path, window, cx),
        }
    }
}

struct NameDialogState {
    rename: InlineRenameState,
    resolved: bool,
}

enum NameConfirmOutcome {
    Cancel,
    Validate(PathBuf),
    Invalid,
}

/// A modal name-entry dialog backed by `gpui_component`'s real dialog layer.
pub struct NameDialog {
    state: Entity<NameDialogState>,
    token: NameDialogToken,
}

impl NameDialog {
    pub fn new(
        original: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
        validate: impl Fn(&Path) -> Result<(), OperationFailure> + 'static,
        on_commit: impl Fn(PathBuf, &mut Window, &mut App) + 'static,
        on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self::build(
            InlineRenameState::new(original),
            window,
            cx,
            validate,
            NameDialogCommit::Plain(Rc::new(on_commit)),
            Rc::new(on_cancel),
        )
    }

    pub fn new_create(
        parent: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
        validate: impl Fn(&Path) -> Result<(), OperationFailure> + 'static,
        on_commit: impl Fn(PathBuf, &mut Window, &mut App) + 'static,
        on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self::build(
            InlineRenameState::new_create(parent),
            window,
            cx,
            validate,
            NameDialogCommit::Plain(Rc::new(on_commit)),
            Rc::new(on_cancel),
        )
    }

    /// Like [`Self::new`], but hands the dialog token to `on_commit` so deferred
    /// callbacks can reject stale commits after Escape or a replacement dialog.
    pub fn new_with_token(
        original: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
        validate: impl Fn(&Path) -> Result<(), OperationFailure> + 'static,
        on_commit: impl Fn(NameDialogToken, PathBuf, &mut Window, &mut App) + 'static,
        on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self::build(
            InlineRenameState::new(original),
            window,
            cx,
            validate,
            NameDialogCommit::WithToken(Rc::new(on_commit)),
            Rc::new(on_cancel),
        )
    }

    /// Like [`Self::new_create`], with the token passed to `on_commit`.
    pub fn new_create_with_token(
        parent: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
        validate: impl Fn(&Path) -> Result<(), OperationFailure> + 'static,
        on_commit: impl Fn(NameDialogToken, PathBuf, &mut Window, &mut App) + 'static,
        on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self::build(
            InlineRenameState::new_create(parent),
            window,
            cx,
            validate,
            NameDialogCommit::WithToken(Rc::new(on_commit)),
            Rc::new(on_cancel),
        )
    }

    pub fn token(&self) -> NameDialogToken {
        self.token
    }

    pub fn snapshot(&self, cx: &App) -> InlineRenameState {
        self.state.read(cx).rename.clone()
    }

    fn build(
        rename: InlineRenameState,
        window: &mut Window,
        cx: &mut Context<Self>,
        validate: impl Fn(&Path) -> Result<(), OperationFailure> + 'static,
        commit: NameDialogCommit,
        on_cancel: NameCancel,
    ) -> Self {
        let token = NameDialogToken::next();
        let initial_text = rename.value.clone();
        let state = cx.new(|_| NameDialogState {
            rename,
            resolved: false,
        });
        let input = cx.new(|cx| InputState::new(window, cx).default_value(initial_text));
        let focus_handle = cx.focus_handle();
        let initial_focus = Rc::new(Cell::new(true));
        let pending: Rc<Cell<Option<NameDialogToken>>> = Rc::new(Cell::new(None));
        let validate: Validator = Rc::new(validate);

        let title: &'static str = if state.read(&*cx).rename.create {
            "New folder"
        } else {
            "Rename"
        };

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
                    if current.resolved {
                        return NameConfirmOutcome::Invalid;
                    }
                    current.rename.set_value(typed);
                    match current.rename.confirm() {
                        Ok(RenameCommit::Unchanged(_)) => NameConfirmOutcome::Cancel,
                        Ok(
                            RenameCommit::Create(path) | RenameCommit::Replacement { to: path, .. },
                        ) => NameConfirmOutcome::Validate(path),
                        Err(reason) => {
                            current.rename.fail(reason);
                            cx.notify();
                            NameConfirmOutcome::Invalid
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
                    NameConfirmOutcome::Validate(path) => match validate(&path) {
                        Ok(()) => {
                            state.update(cx, |current, _| current.resolved = true);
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
                                    commit.invoke(token, path, window, app);
                                });
                            });
                            true
                        }
                        Err(failure) => {
                            state.update(cx, |current, cx| {
                                current.rename.fail(failure.reason);
                                cx.notify();
                            });
                            false
                        }
                    },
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
                if state.read(cx).resolved {
                    // A commit is already queued; clearing `pending` above makes
                    // its deferred callback a no-op without a second cancel.
                    return false;
                }
                state.update(cx, |current, cx| {
                    current.rename.cancel();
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
            let error = state_for_render.read(cx).rename.error.clone();
            let confirm_click = confirm_click.clone();
            let cancel_click = cancel_click.clone();
            dialog
                .keyboard(false)
                .overlay_closable(false)
                .title(title)
                .child(
                    div()
                        .id(("name-dialog-content", token.as_u64()))
                        .track_focus(&focus_handle)
                        .key_context(DIALOG_CONTEXT)
                        .on_action(action_listener(on_confirm.clone()))
                        .on_action(action_listener(on_cancel_action.clone()))
                        .child(Input::new(&input))
                        .when_some(error, |this, error| {
                            this.child(div().text_color(cx.theme().danger).child(error))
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
                                    Button::new("name-dialog-ok")
                                        .label("OK")
                                        .with_variant(ButtonVariant::Primary)
                                        .on_click(click_listener(confirm_click)),
                                )
                                .child(
                                    Button::new("name-dialog-cancel")
                                        .label("Cancel")
                                        .on_click(click_listener(cancel_click)),
                                ),
                        ),
                )
        });

        Self { state, token }
    }
}

impl Render for NameDialog {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // The visible UI lives in gpui-component's dialog layer. This entity is
        // the retained lifecycle/token handle for the caller.
        div().id("name-dialog-anchor")
    }
}
