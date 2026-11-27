use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Window, div,
};
use gpui_component::ActiveTheme as _;
use gpui_component::WindowExt as _;
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_component::input::{Input, InputState};
use gpui_component::progress::Progress;
use stoa_core::api::{Conflict, Operation};

use crate::dialogs::actions::{CancelRename, ConfirmRename, RENAME_CONTEXT};
use crate::dialogs::cancel::{CancelOperation, OperationId, request_cancel};
use crate::dialogs::state::{
    ConflictAction, ConflictChoiceState, ConflictDecision, DeleteConfirmation, InlineRenameState,
    OperationFailure, ProgressState,
};

pub fn open_conflict_dialog(
    window: &mut Window,
    cx: &mut App,
    conflicts: Vec<Conflict>,
    on_resolve: impl Fn(Vec<ConflictDecision>) + 'static,
    on_cancel: impl Fn() + 'static,
) {
    let state = cx.new(|_| ConflictChoiceState::new(conflicts));
    let input = cx.new(|cx| InputState::new(window, cx).placeholder("New name"));
    let resolve = Rc::new(on_resolve);
    let cancel = Rc::new(on_cancel);
    let initial_focus = Rc::new(Cell::new(true));

    let confirm_state = state.clone();
    let confirm_input = input.clone();
    let confirm_callback = resolve.clone();
    let confirm = Rc::new(
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| -> bool {
            let name = confirm_input.read(cx).value().to_string();
            confirm_state.update(cx, |current, _| current.set_rename_to(name));
            match confirm_state.update(cx, |current, _| current.confirm()) {
                Some(decisions) => {
                    confirm_callback(decisions);
                    true
                }
                None => {
                    cx.notify(confirm_state.entity_id());
                    false
                }
            }
        },
    );

    let cancel_state = state.clone();
    let cancel_callback = cancel.clone();
    let cancel_handler = Rc::new(
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| -> bool {
            cancel_state.update(cx, |current, _| current.cancel());
            cancel_callback();
            true
        },
    );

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
        let select_rename_input = input.clone();
        let toggle_all = state.clone();
        let on_ok = confirm.clone();
        let on_cancel = cancel_handler.clone();
        dialog
            .title("File conflict")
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
                Checkbox::new("apply-to-all")
                    .label("Apply to all")
                    .checked(apply_to_all)
                    .on_click(move |checked, _, cx| {
                        toggle_all.update(cx, |current, _| current.set_apply_to_all(*checked));
                    }),
            )
            .on_ok(move |event, window, cx| on_ok(event, window, cx))
            .on_cancel(move |event, window, cx| on_cancel(event, window, cx))
            .footer(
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
                            .on_click(move |_, window, cx| {
                                select_rename.update(cx, |current, _| {
                                    current.set_action(ConflictAction::Rename)
                                });
                                select_rename_input.focus_handle(cx).focus(window, cx);
                            }),
                    )
                    .child(
                        DialogAction::new().child(
                            Button::new("conflict-apply")
                                .label("Apply")
                                .with_variant(ButtonVariant::Primary),
                        ),
                    )
                    .child(DialogClose::new().trigger(|button| button.label("Cancel"))),
            )
    });
}

pub fn open_delete_confirmation(
    window: &mut Window,
    cx: &mut App,
    paths: Vec<PathBuf>,
    on_confirm: impl Fn(Operation) + 'static,
    on_cancel: impl Fn() + 'static,
) {
    let state = cx.new(|_| DeleteConfirmation::new(paths, true));
    let confirm_callback = Rc::new(on_confirm);
    let cancel_callback = Rc::new(on_cancel);
    window.open_dialog(cx, move |dialog, _, cx| {
        let confirmation = state.read(cx);
        let lines: Vec<String> = confirmation
            .paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        let on_ok_state = state.clone();
        let on_ok_callback = confirm_callback.clone();
        let on_cancel_state = state.clone();
        let on_cancel_callback = cancel_callback.clone();
        dialog
            .title("Delete permanently?")
            .child(format!(
                "Permanently delete {} item(s):",
                confirmation.paths.len()
            ))
            .children(lines.into_iter().map(|line| div().child(line)))
            .on_ok(move |_, _, cx| {
                let operation = on_ok_state.update(cx, |current, _| current.confirm());
                match operation {
                    Some(operation) => {
                        on_ok_callback(operation);
                        true
                    }
                    None => false,
                }
            })
            .on_cancel(move |_, _, cx| {
                on_cancel_state.update(cx, |current, _| current.cancel());
                on_cancel_callback();
                true
            })
            .footer(
                DialogFooter::new()
                    .child(
                        DialogAction::new().child(
                            Button::new("delete-permanently")
                                .label("Delete")
                                .with_variant(ButtonVariant::Danger),
                        ),
                    )
                    .child(DialogClose::new().trigger(|button| button.label("Cancel"))),
            )
    });
}

pub fn open_error_dialog(window: &mut Window, cx: &mut App, failure: OperationFailure) {
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Operation failed")
            .child(failure.to_string())
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| button.label("Close"))),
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

pub struct InlineRenameView {
    state: InlineRenameState,
    input: Entity<InputState>,
    validate: Validator,
    on_commit: Rc<dyn Fn(PathBuf)>,
    on_cancel: Rc<dyn Fn()>,
}

impl InlineRenameView {
    pub fn new(
        original: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
        validate: impl Fn(&Path) -> Result<(), OperationFailure> + 'static,
        on_commit: impl Fn(PathBuf) + 'static,
        on_cancel: impl Fn() + 'static,
    ) -> Self {
        let state = InlineRenameState::new(original);
        let input = cx.new(|cx| InputState::new(window, cx).default_value(state.value.clone()));
        input.focus_handle(cx).focus(window, cx);
        Self {
            state,
            input,
            validate: Rc::new(validate),
            on_commit: Rc::new(on_commit),
            on_cancel: Rc::new(on_cancel),
        }
    }

    pub fn state(&self) -> &InlineRenameState {
        &self.state
    }

    fn confirm(&mut self, _: &ConfirmRename, _: &mut Window, cx: &mut Context<Self>) {
        self.state.value = self.input.read(cx).value().to_string();
        let target = match self.state.confirm() {
            Ok(target) => target,
            Err(reason) => {
                self.state.fail(reason);
                cx.notify();
                return;
            }
        };
        match (self.validate)(&target) {
            Ok(()) => (self.on_commit)(target),
            Err(failure) => {
                self.state.fail(failure.reason);
                cx.notify();
            }
        }
    }

    fn cancel(&mut self, _: &CancelRename, _: &mut Window, cx: &mut Context<Self>) {
        self.state.cancel();
        (self.on_cancel)();
        cx.notify();
    }
}

impl Render for InlineRenameView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context(RENAME_CONTEXT)
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .child(Input::new(&self.input))
            .when_some(self.state.error.clone(), |this, error| {
                this.child(div().text_color(cx.theme().danger).child(error))
            })
    }
}
