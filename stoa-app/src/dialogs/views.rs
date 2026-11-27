use std::cell::Cell;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Action, App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable as _,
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
use stoa_core::api::{Conflict, Operation};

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

fn lossy_name(value: &impl AsRef<OsStr>) -> String {
    value.as_ref().to_string_lossy().into_owned()
}

fn action_listener<A, F>(handler: Rc<F>) -> impl Fn(&A, &mut Window, &mut App) + 'static
where
    A: Action,
    F: Fn(&A, &mut Window, &mut App) + 'static,
{
    move |action, window, cx| handler(action, window, cx)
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

    let confirm = {
        let state = state.clone();
        let input = input.clone();
        let callback = resolve.clone();
        Rc::new(
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| -> bool {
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
            },
        )
    };

    let dismiss = {
        let state = state.clone();
        let callback = cancel.clone();
        Rc::new(
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| -> bool {
                state.update(cx, |current, _| current.cancel());
                callback(window, cx);
                true
            },
        )
    };

    let on_confirm = {
        let confirm = confirm.clone();
        Rc::new(
            move |_: &ConfirmDialogAction, window: &mut Window, cx: &mut App| {
                if confirm(&ClickEvent::default(), window, cx) {
                    window.close_dialog(cx);
                }
            },
        )
    };
    let on_cancel = {
        let dismiss = dismiss.clone();
        Rc::new(
            move |_: &CancelDialogAction, window: &mut Window, cx: &mut App| {
                if dismiss(&ClickEvent::default(), window, cx) {
                    window.close_dialog(cx);
                }
            },
        )
    };
    let on_cancel_operation = {
        let dismiss = dismiss.clone();
        Rc::new(
            move |_: &CancelOperationAction, window: &mut Window, cx: &mut App| {
                if dismiss(&ClickEvent::default(), window, cx) {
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
        let confirm_click = confirm.clone();
        let dismiss_click = dismiss.clone();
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
                                    .on_click(move |_, window, cx| {
                                        if confirm_click(&ClickEvent::default(), window, cx) {
                                            window.close_dialog(cx);
                                        }
                                    }),
                            )
                            .child(Button::new("conflict-cancel").label("Cancel").on_click(
                                move |_, window, cx| {
                                    if dismiss_click(&ClickEvent::default(), window, cx) {
                                        window.close_dialog(cx);
                                    }
                                },
                            )),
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

    let confirm = {
        let state = state.clone();
        let callback = confirm_callback.clone();
        Rc::new(
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| -> bool {
                let Some(operation) = state.update(cx, |current, _| current.confirm()) else {
                    return false;
                };
                callback(operation, window, cx);
                true
            },
        )
    };
    let dismiss = {
        let state = state.clone();
        let callback = cancel_callback.clone();
        Rc::new(
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| -> bool {
                state.update(cx, |current, _| current.cancel());
                callback(window, cx);
                true
            },
        )
    };
    let on_confirm = {
        let confirm = confirm.clone();
        Rc::new(
            move |_: &ConfirmDialogAction, window: &mut Window, cx: &mut App| {
                if confirm(&ClickEvent::default(), window, cx) {
                    window.close_dialog(cx);
                }
            },
        )
    };
    let on_cancel = {
        let dismiss = dismiss.clone();
        Rc::new(
            move |_: &CancelDialogAction, window: &mut Window, cx: &mut App| {
                if dismiss(&ClickEvent::default(), window, cx) {
                    window.close_dialog(cx);
                }
            },
        )
    };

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
        let confirm_click = confirm.clone();
        let dismiss_click = dismiss.clone();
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
                                    .on_click(move |_, window, cx| {
                                        if confirm_click(&ClickEvent::default(), window, cx) {
                                            window.close_dialog(cx);
                                        }
                                    }),
                            )
                            .child(Button::new("delete-cancel").label("Cancel").on_click(
                                move |_, window, cx| {
                                    if dismiss_click(&ClickEvent::default(), window, cx) {
                                        window.close_dialog(cx);
                                    }
                                },
                            )),
                    ),
            )
    });
}

pub fn open_error_dialog(window: &mut Window, cx: &mut App, failure: OperationFailure) {
    let scope_focus = cx.focus_handle();
    let initial_focus = Cell::new(true);
    let dismiss = Rc::new(
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| -> bool {
            window.close_dialog(cx);
            true
        },
    );
    let on_confirm = {
        let dismiss = dismiss.clone();
        Rc::new(
            move |_: &ConfirmDialogAction, window: &mut Window, cx: &mut App| {
                dismiss(&ClickEvent::default(), window, cx);
            },
        )
    };
    let on_cancel = {
        let dismiss = dismiss.clone();
        Rc::new(
            move |_: &CancelDialogAction, window: &mut Window, cx: &mut App| {
                dismiss(&ClickEvent::default(), window, cx);
            },
        )
    };

    window.open_dialog(cx, move |dialog, window, cx| {
        if initial_focus.replace(false) {
            scope_focus.focus(window, cx);
        }
        let close_click = dismiss.clone();
        dialog
            .keyboard(false)
            .title("Operation failed")
            .child(
                div()
                    .id("error-dialog-content")
                    .track_focus(&scope_focus)
                    .key_context(DIALOG_CONTEXT)
                    .on_action(action_listener(on_confirm.clone()))
                    .on_action(action_listener(on_cancel.clone()))
                    .child(failure.to_string()),
            )
            .footer(
                div()
                    .id("error-dialog-footer")
                    .key_context(DIALOG_CONTEXT)
                    .on_action(action_listener(on_confirm.clone()))
                    .on_action(action_listener(on_cancel.clone()))
                    .child(
                        DialogFooter::new().child(
                            Button::new("error-close").label("Close").on_click(
                                move |_, window, cx| {
                                    close_click(&ClickEvent::default(), window, cx);
                                },
                            ),
                        ),
                    ),
            )
    });
}

#[derive(Clone)]
pub struct ProgressPanel {
    state: Arc<Mutex<ProgressState>>,
    canceller: Arc<dyn CancelOperation>,
    id: OperationId,
}

impl ProgressPanel {
    pub fn new(
        state: Arc<Mutex<ProgressState>>,
        canceller: Arc<dyn CancelOperation>,
        id: OperationId,
    ) -> Self {
        Self {
            state,
            canceller,
            id,
        }
    }

    pub fn snapshot(&self) -> ProgressState {
        self.state.lock().unwrap().clone()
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
        let canceller = self.canceller.clone();
        let state = self.state.clone();
        let id = self.id;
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
                        request_cancel(&canceller.cancel_handle(id));
                        state.lock().unwrap().cancel();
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
type InlineCommit = Rc<dyn Fn(PathBuf, &mut Window, &mut App)>;
type InlineCancel = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct InlineRenameView {
    state: InlineRenameState,
    input: Entity<InputState>,
    validate: Validator,
    on_commit: InlineCommit,
    on_cancel: InlineCancel,
    focus_handle: FocusHandle,
}

impl InlineRenameView {
    pub fn new(
        original: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
        validate: impl Fn(&Path) -> Result<(), OperationFailure> + 'static,
        on_commit: impl Fn(PathBuf, &mut Window, &mut App) + 'static,
        on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self::with_state(
            InlineRenameState::new(original),
            window,
            cx,
            validate,
            on_commit,
            on_cancel,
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
        Self::with_state(
            InlineRenameState::new_create(parent),
            window,
            cx,
            validate,
            on_commit,
            on_cancel,
        )
    }

    fn with_state(
        state: InlineRenameState,
        window: &mut Window,
        cx: &mut Context<Self>,
        validate: impl Fn(&Path) -> Result<(), OperationFailure> + 'static,
        on_commit: impl Fn(PathBuf, &mut Window, &mut App) + 'static,
        on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        let initial_text = lossy_name(&state.value);
        let input = cx.new(|cx| InputState::new(window, cx).default_value(initial_text));
        input.focus_handle(cx).focus(window, cx);
        Self {
            state,
            input,
            validate: Rc::new(validate),
            on_commit: Rc::new(on_commit),
            on_cancel: Rc::new(on_cancel),
            focus_handle: cx.focus_handle(),
        }
    }

    pub fn state(&self) -> &InlineRenameState {
        &self.state
    }

    fn confirm(&mut self, _: &ConfirmDialogAction, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value().to_string();
        self.state.set_value(typed);
        match self.state.confirm() {
            Ok(RenameCommit::Unchanged(_)) => {
                (self.on_cancel)(window, cx);
                cx.notify();
            }
            Ok(RenameCommit::Create(path) | RenameCommit::Replacement { to: path, .. }) => {
                match (self.validate)(&path) {
                    Ok(()) => (self.on_commit)(path, window, cx),
                    Err(failure) => {
                        self.state.fail(failure.reason);
                        cx.notify();
                    }
                }
            }
            Err(reason) => {
                self.state.fail(reason);
                cx.notify();
            }
        }
    }

    fn cancel(&mut self, _: &CancelDialogAction, window: &mut Window, cx: &mut Context<Self>) {
        self.state.cancel();
        (self.on_cancel)(window, cx);
        cx.notify();
    }
}

impl Render for InlineRenameView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("inline-rename")
            .track_focus(&self.focus_handle)
            .key_context(DIALOG_CONTEXT)
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .child(Input::new(&self.input))
            .when_some(self.state.error.clone(), |this, error| {
                this.child(div().text_color(cx.theme().danger).child(error))
            })
            .focus_trap("inline-rename", &self.focus_handle)
    }
}
