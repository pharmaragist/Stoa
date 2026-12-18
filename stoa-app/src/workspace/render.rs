use super::*;

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.theme().semantic_tokens();
        let width_list = self.list.clone();
        let preview_visible = self.preview.read(cx).visible();
        let preview_width = tokens.spacing.xxl * self.preview.read(cx).width_steps();
        let grid = self.settings.snapshot().view_mode == ViewMode::Grid;

        let root = div()
            .id("stoa-root")
            .size_full()
            .flex()
            .flex_col()
            .bg(tokens.colors.background)
            .text_color(tokens.colors.foreground)
            .key_context("global")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this: &mut Self, _: &MouseDownEvent, _, cx| {
                    this.list.update(cx, |list, cx| list.clear_selection(cx));
                }),
            )
            .on_action(cx.listener(|this: &mut Self, _: &actions::Open, _, cx| {
                this.list.update(cx, |list, cx| list.activate_focused(cx));
            }))
            .on_action(
                cx.listener(|this: &mut Self, action: &actions::OpenWith, _, cx| {
                    let paths = this.absolute_paths(this.selected_paths(cx), cx);
                    if paths.is_empty() {
                        this.report(&"Select an item to open", cx);
                        return;
                    }
                    this.launch_open_with(action.desktop_entry.clone(), paths, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, action: &actions::ExtensionAction, _, cx| {
                    let paths = this.absolute_paths(this.selected_paths(cx), cx);
                    if paths.is_empty() {
                        this.report(&"Select items first", cx);
                        return;
                    }
                    this.run_extension_action(
                        action.plugin.clone(),
                        action.command.clone(),
                        paths,
                        cx,
                    );
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::OpenWithSecondary, _, cx| {
                    let Some(entry) = this.primary_entry(cx) else {
                        this.report(&"Select a file to open", cx);
                        return;
                    };
                    let apps =
                        open_with::apps_for_entries(std::slice::from_ref(&entry), Some(&entry));
                    let Some(app) = apps.get(1) else {
                        this.report(&"No second application is available", cx);
                        return;
                    };
                    let paths = this.absolute_paths(this.selected_paths(cx), cx);
                    this.launch_open_with(app.desktop_entry.clone(), paths, cx);
                }),
            )
            .on_action(cx.listener(
                |this: &mut Self, _: &actions::ChangeDefaultApp, window, cx| {
                    this.open_change_default(window, cx);
                },
            ))
            .on_action(cx.listener(
                |this: &mut Self, _: &actions::ChooseApplication, window, cx| {
                    this.open_app_chooser(window, cx);
                },
            ))
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::GoToParent, window, cx| {
                    this.apply_nav_command(NavCommand::GoToParent, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::GoBack, window, cx| {
                    this.apply_nav_command(NavCommand::GoBack, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::GoForward, window, cx| {
                    this.apply_nav_command(NavCommand::GoForward, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::OpenLocation, window, cx| {
                    this.apply_nav_command(NavCommand::OpenLocation, window, cx);
                }),
            )
            .on_action(cx.listener(
                |this: &mut Self, _: &actions::ConfirmLocation, window, cx| {
                    this.apply_nav_command(NavCommand::ConfirmLocation, window, cx);
                },
            ))
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::CancelLocation, window, cx| {
                    this.apply_nav_command(NavCommand::CancelLocation, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::StartFilter, window, cx| {
                    this.begin_filter(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ApplyFilter, window, cx| {
                    this.filter.update(cx, |bar, cx| bar.accept(window, cx));
                    this.focus_list(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ClearFilter, window, cx| {
                    this.clear_filter(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::CreateFolder, window, cx| {
                    this.begin_create_folder(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::Rename, window, cx| {
                    this.begin_rename(window, cx);
                }),
            )
            .on_action(cx.listener(
                |this: &mut Self, action: &actions::NewFromTemplate, window, cx| {
                    this.begin_create_from_template(action.template.clone(), window, cx);
                },
            ))
            .on_action(cx.listener(|this: &mut Self, _: &actions::Copy, _, cx| {
                this.copy_selection(false, cx);
            }))
            .on_action(cx.listener(|this: &mut Self, _: &actions::Cut, _, cx| {
                this.copy_selection(true, cx);
            }))
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::Paste, window, cx| {
                    this.paste(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::Trash, window, cx| {
                    let paths = this.absolute_paths(this.selected_paths(cx), cx);
                    if paths.is_empty() {
                        this.report(&"Select items to trash", cx);
                        return;
                    }
                    this.enqueue_operation(Operation::Trash { paths }, window, cx);
                }),
            )
            .on_action(cx.listener(
                |this: &mut Self, _: &actions::DeletePermanently, window, cx| {
                    this.delete_permanently(window, cx);
                },
            ))
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::Undo, window, cx| {
                    this.undo(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::SortByName, _, cx| {
                    this.list
                        .update(cx, |list, cx| list.set_sort_key(SortKey::Name, cx));
                    this.sync_filter_context(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::SortBySize, _, cx| {
                    this.list
                        .update(cx, |list, cx| list.set_sort_key(SortKey::Size, cx));
                    this.sync_filter_context(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::SortByModified, _, cx| {
                    this.list
                        .update(cx, |list, cx| list.set_sort_key(SortKey::Modified, cx));
                    this.sync_filter_context(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::SortByCreated, _, cx| {
                    this.list
                        .update(cx, |list, cx| list.set_sort_key(SortKey::Created, cx));
                    this.sync_filter_context(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::SortByAccessed, _, cx| {
                    this.list
                        .update(cx, |list, cx| list.set_sort_key(SortKey::Accessed, cx));
                    this.sync_filter_context(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::SortByType, _, cx| {
                    this.list
                        .update(cx, |list, cx| list.set_sort_key(SortKey::Kind, cx));
                    this.sync_filter_context(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::SortAscending, _, cx| {
                    this.list.update(cx, |list, cx| {
                        list.set_sort_direction(SortDirection::Ascending, cx)
                    });
                    this.sync_filter_context(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::SortDescending, _, cx| {
                    this.list.update(cx, |list, cx| {
                        list.set_sort_direction(SortDirection::Descending, cx)
                    });
                    this.sync_filter_context(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ToggleSortDirection, _, cx| {
                    let direction = this.list.read(cx).options().sort_direction.toggle();
                    this.list
                        .update(cx, |list, cx| list.set_sort_direction(direction, cx));
                    this.sync_filter_context(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ToggleHidden, _, cx| {
                    let mut snapshot = this.settings.snapshot();
                    snapshot.show_hidden = !this.list.read(cx).options().show_hidden;
                    this.settings.update(snapshot);
                    this.settings.queue_write(cx.background_executor());
                    this.apply_visual_settings(snapshot, cx);
                    this.sync_filter_context(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::TogglePreview, _, cx| {
                    if let Some(message) = this.preview.update(cx, |preview, cx| preview.toggle(cx))
                    {
                        this.report(&message, cx);
                    }
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::CancelOperation, _, cx| {
                    if let Some(id) = this.active_operation {
                        this.cancel_operation(id, cx);
                    }
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ToggleSidebar, _, cx| {
                    this.toggle_sidebar(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::NewTab, window, cx| {
                    this.new_tab(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::CloseTab, window, cx| {
                    this.close_active_tab(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::NextTab, window, cx| {
                    this.next_tab(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::PreviousTab, window, cx| {
                    this.previous_tab(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ShowSettings, window, cx| {
                    this.open_settings(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ViewAsList, _, cx| {
                    this.set_view_mode(ViewMode::List, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ViewAsGrid, _, cx| {
                    this.set_view_mode(ViewMode::Grid, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ShowProperties, window, cx| {
                    this.open_properties(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::PinCurrentFolder, _, cx| {
                    this.pin_current(cx);
                }),
            )
            .child(
                div()
                    .id("stoa-workspace")
                    .size_full()
                    .flex()
                    .when(self.sidebar_open, |workspace| {
                        workspace.child(
                            div()
                                .id("stoa-sidebar")
                                .relative()
                                .w(tokens.spacing.xxl * self.settings.snapshot().sidebar_width)
                                .flex_shrink_0()
                                .border_r(tokens.spacing.hairline)
                                .border_color(tokens.colors.border)
                                .child(self.sidebar.clone()),
                        )
                    })
                    .child(
                        div()
                            .id("stoa-main")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .child(
                                div()
                                    .id("stoa-nav")
                                    .h(px(50.))
                                    .flex()
                                    .items_center()
                                    .pl(tokens.spacing.lg)
                                    .child(div().flex_1().child(self.nav.clone())),
                            )
                            .child(self.render_tab_bar(cx))
                            .when_some(self.picker, |main, mode| {
                                main.child(
                                    div()
                                        .id("stoa-picker-bar")
                                        .h(px(48.))
                                        .flex()
                                        .items_center()
                                        .gap(tokens.spacing.md)
                                        .px(tokens.spacing.lg)
                                        .bg(tokens.colors.muted)
                                        .border_b(tokens.spacing.hairline)
                                        .border_color(tokens.colors.border)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|_, _: &MouseDownEvent, _, cx| {
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .text_size(tokens.typography.sm.size)
                                                .text_color(tokens.colors.muted_foreground)
                                                .child(mode.label()),
                                        )
                                        .child(
                                            crate::chrome::dialog_text(
                                                "picker-cancel",
                                                "Cancel",
                                                cx,
                                            )
                                            .on_click(cx.listener(|_, _, _, cx| cx.quit())),
                                        )
                                        .child(
                                            crate::chrome::filled("picker-choose", "Choose", cx)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.pick_current(cx);
                                                })),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .id("stoa-content-stack")
                                    .flex_1()
                                    .min_h_0()
                                    .flex()
                                    .child(
                                        div()
                                            .id("stoa-list-area")
                                            .relative()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .when(grid, |area| area.p(tokens.spacing.md))
                                            .child(
                                                div()
                                                    .on_children_prepainted(move |bounds, _, cx| {
                                                        let Some(slot) = bounds.first() else {
                                                            return;
                                                        };
                                                        width_list.update(cx, |list, cx| {
                                                            list.set_content_width(
                                                                slot.size.width,
                                                                cx,
                                                            );
                                                        });
                                                    })
                                                    .id("stoa-list-slot")
                                                    .flex_1()
                                                    .min_h_0()
                                                    .child(self.list.clone()),
                                            )
                                            .child(
                                                div()
                                                    .id("stoa-filter")
                                                    .absolute()
                                                    .top(tokens.spacing.xs)
                                                    .right(tokens.spacing.md)
                                                    .w(px(320.))
                                                    .child(self.filter.clone()),
                                            ),
                                    )
                                    .when(preview_visible, |stack| {
                                        stack.child(
                                            div()
                                                .id("stoa-preview")
                                                .w(preview_width)
                                                .flex_shrink_0()
                                                .child(self.preview.clone()),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id("stoa-progress")
                                    .when_some(self.progress.clone(), |slot, panel| {
                                        slot.child(panel)
                                    }),
                            )
                            .child(div().id("stoa-status").child(self.status.clone())),
                    ),
            );

        root
    }
}
