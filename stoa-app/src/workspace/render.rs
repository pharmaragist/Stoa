use super::*;
use gpui::ClickEvent;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, Selectable as _, Sizable as _, Size};

impl Workspace {
    fn mutate_setting(&mut self, cx: &mut Context<Self>, apply: impl FnOnce(&mut SettingsSnapshot)) {
        let mut next = self.settings.snapshot();
        apply(&mut next);
        self.settings.update(next);
        self.settings.queue_write(cx.background_executor());
        self.apply_visual_settings(self.settings.snapshot(), cx);
    }

    fn navigate_opt_dir(&mut self, dir: Option<PathBuf>, label: &str, cx: &mut Context<Self>) {
        if let Some(path) = dir {
            self.navigate_path(&path, cx);
        } else {
            self.report(MessageKind::Warning, format!("{label} folder unavailable"), cx);
        }
    }

    pub(super) fn open_disk_cleanup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.current_dir(cx);
        self.open_disk_cleanup_for(
            dir,
            stoa_app::disk_cleanup::CleanupScope::SafeCaches,
            window,
            cx,
        );
    }

    pub(super) fn open_disk_cleanup_for(
        &mut self,
        dir: PathBuf,
        initial_scope: stoa_app::disk_cleanup::CleanupScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.operations_open {
            self.operations_open = false;
            cx.notify();
        }
        let weak_open = cx.entity().downgrade();
        let weak_close = weak_open.clone();
        let handle = self.window;
        self.preview.update(cx, |preview, cx| {
            preview.show_disk_cleanup(
                dir,
                initial_scope,
                window,
                cx,
                move |path, _, app_cx| {
                    let target_dir = if path.is_dir() {
                        path
                    } else {
                        path.parent().map(Path::to_path_buf).unwrap_or(path)
                    };
                    defer_with_window(
                        app_cx,
                        handle,
                        weak_open.clone(),
                        move |this, window, cx| {
                            this.open_path_deferred(target_dir, true, cx);
                            this.focus_list(window, cx);
                        },
                    );
                },
                move |app_cx| {
                    defer_with_window(
                        app_cx,
                        handle,
                        weak_close.clone(),
                        |this, window, cx| {
                            this.focus_list(window, cx);
                        },
                    );
                },
            );
        });
    }

    fn sync_sidebar_auto_collapse(
        &mut self,
        window: &Window,
        tokens: &gpui_component::SemanticThemeTokens,
        right_width_steps: Option<f32>,
    ) {
        let snapshot = self.settings.snapshot();
        if !snapshot.auto_collapse_sidebar {
            return;
        }
        let viewport_w = window.viewport_size().width;
        if viewport_w <= px(0.) {
            return;
        }
        let step_px = tokens.spacing.xxl;
        let sidebar_w = step_px * snapshot.sidebar_width;
        let right_w = right_width_steps.map_or(px(0.), |steps| step_px * steps);
        let actions_w = px(50.);
        let main_if_open = viewport_w - actions_w - right_w - sidebar_w;

        let active_tab = self.tabs.active();
        let horizontal_split = active_tab.split()
            && !active_tab.zoomed()
            && matches!(
                active_tab.layout(),
                stoa_app::tabs::LayoutNode::Split {
                    axis: stoa_app::tabs::SplitAxis::Horizontal,
                    ..
                }
            );
        let (collapse_at, expand_at) = if horizontal_split {
            (px(680.), px(740.))
        } else {
            (px(480.), px(540.))
        };
        let is_narrow = if self.sidebar_open {
            main_if_open < collapse_at
        } else {
            main_if_open < expand_at
        };

        // Edge-triggered so a manual toggle while narrow is never immediately overridden.
        if is_narrow && !self.sidebar_narrow {
            if self.sidebar_open {
                self.sidebar_open = false;
                self.sidebar_auto_collapsed = true;
            }
        } else if !is_narrow && self.sidebar_narrow && !self.sidebar_open && self.sidebar_auto_collapsed {
            self.sidebar_open = true;
            self.sidebar_auto_collapsed = false;
        }
        self.sidebar_narrow = is_narrow;
    }

    fn render_actions_strip(
        &self,
        tokens: &gpui_component::SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let muted = tokens.colors.muted_foreground;
        let icon = |name: gpui_kit_assets::IconName, active: bool| {
            Icon::default()
                .path(name.path())
                .w(px(18.))
                .h(px(18.))
                .text_color(if active { tokens.colors.primary } else { muted })
        };
        let hidden = self.settings.snapshot().show_hidden;
        let split = self.tabs.active().split();
        let operations = self.operations_open;
        let busy =
            self.active_operation.is_some() || !self.pending.is_empty() || self.undo_running;
        let current = self.current_dir(cx);
        let (quick_places, quick_drives): (
            Vec<(&'static str, &'static str, PathBuf)>,
            Vec<(SharedString, SharedString, PathBuf)>,
        ) = if self.sidebar_open {
            (Vec::new(), Vec::new())
        } else {
            let mut places = Vec::new();
            if let Some(p) = dirs::home_dir() {
                places.push(("Home", stoa_app::system_icons::SIDEBAR_USER_HOME_ICON, p));
            }
            if let Some(p) = dirs::desktop_dir() {
                places.push(("Desktop", stoa_app::system_icons::SIDEBAR_FRAME_ICON, p));
            }
            if let Some(p) = dirs::document_dir() {
                places.push((
                    "Documents",
                    stoa_app::system_icons::SIDEBAR_FOLDER_DOCUMENTS_ICON,
                    p,
                ));
            }
            if let Some(p) = dirs::download_dir() {
                places.push((
                    "Downloads",
                    stoa_app::system_icons::SIDEBAR_FOLDER_DOWNLOAD_ICON,
                    p,
                ));
            }
            if let Some(p) = dirs::audio_dir() {
                places.push((
                    "Music",
                    stoa_app::system_icons::SIDEBAR_FOLDER_MUSIC_ICON,
                    p,
                ));
            }
            if let Some(p) = dirs::picture_dir() {
                places.push(("Pictures", stoa_app::system_icons::SIDEBAR_GALLERY_ICON, p));
            }
            if let Some(p) = dirs::video_dir() {
                places.push((
                    "Videos",
                    stoa_app::system_icons::SIDEBAR_FOLDER_VIDEOS_ICON,
                    p,
                ));
            }
            let drives = self.sidebar.read(cx).quick_drives();
            let drives = if drives.is_empty() {
                vec![(
                    SharedString::new_static("File System"),
                    SharedString::new_static(stoa_app::system_icons::SIDEBAR_HARD_DRIVE_ICON),
                    PathBuf::from("/"),
                )]
            } else {
                drives
            };
            (places, drives)
        };
        let path_icon = |path: SharedString, active: bool| {
            Icon::default()
                .path(path)
                .w(px(18.))
                .h(px(18.))
                .text_color(if active { tokens.colors.primary } else { muted })
        };
        let has_quick_nav = !quick_places.is_empty() || !quick_drives.is_empty();
        div()
            .id("stoa-actions-strip")
            .w(px(50.))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .py(tokens.spacing.sm)
            .bg(tokens.colors.surface)
            .child(
                div()
                    .id("actions-quick-nav")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(tokens.spacing.xs)
                    .children(quick_places.into_iter().enumerate().map(|(i, (label, icon_path, path))| {
                        let active = current == path;
                        Button::new(("actions-place", i))
                            .ghost()
                            .with_size(Size::Small)
                            .w(px(36.))
                            .h(px(36.))
                            .rounded_full()
                            .tooltip(label)
                            .selected(active)
                            .toggled(active)
                            .when(active, |button| button.bg(tokens.colors.selection))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.open_path_deferred(path.clone(), false, cx);
                            }))
                            .child(path_icon(SharedString::new_static(icon_path), active))
                    }))
                    .when(has_quick_nav, |col| {
                        col.child(
                            div()
                                .w(px(24.))
                                .h(tokens.spacing.hairline)
                                .my(tokens.spacing.xxs)
                                .bg(tokens.colors.border),
                        )
                    })
                    .children(quick_drives.into_iter().enumerate().map(|(i, (label, icon_path, path))| {
                        let active = current == path;
                        Button::new(("actions-drive", i))
                            .ghost()
                            .with_size(Size::Small)
                            .w(px(36.))
                            .h(px(36.))
                            .rounded_full()
                            .tooltip(label)
                            .selected(active)
                            .toggled(active)
                            .when(active, |button| button.bg(tokens.colors.selection))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.open_path_deferred(path.clone(), false, cx);
                            }))
                            .child(path_icon(icon_path, active))
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(tokens.spacing.xs)
                    .child(
                        div()
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                        Button::new("actions-operations")
                            .ghost()
                            .with_size(Size::Small)
                            .w(px(36.))
                            .h(px(36.))
                            .rounded_full()
                            .tooltip("File operations")
                            .selected(operations)
                            .toggled(operations)
                            .when(operations, |button| button.bg(tokens.colors.selection))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.toggle_operations(cx);
                            }))
                            .child(icon(gpui_kit_assets::IconName::ListTodo, operations)),
                    )
                    .when(busy, |slot| {
                        slot.child(
                            div()
                                .absolute()
                                .top(px(1.))
                                .right(px(1.))
                                .w(px(8.))
                                .h(px(8.))
                                .rounded_full()
                                .bg(tokens.colors.primary)
                                .border_2()
                                .border_color(tokens.colors.surface),
                        )
                    }),
            )
            .child(
                Button::new("actions-disk-cleanup")
                    .ghost()
                    .with_size(Size::Small)
                    .w(px(36.))
                    .h(px(36.))
                    .rounded_full()
                    .tooltip("Disk cleanup")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_disk_cleanup(window, cx);
                    }))
                    .child(icon(gpui_kit_assets::IconName::Broom, false)),
            )
            .child(
                Button::new("actions-new-folder")
                    .ghost()
                    .with_size(Size::Small)
                    .w(px(36.))
                    .h(px(36.))
                    .rounded_full()
                    .tooltip("New folder")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.begin_create_folder(window, cx);
                    }))
                    .child(icon(gpui_kit_assets::IconName::FolderPlus, false)),
            )
            .child(
                Button::new("actions-toggle-split")
                    .ghost()
                    .with_size(Size::Small)
                    .w(px(36.))
                    .h(px(36.))
                    .rounded_full()
                    .tooltip("Toggle split view")
                    .selected(split)
                    .toggled(split)
                    .when(split, |button| button.bg(tokens.colors.selection))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.toggle_split(cx);
                    }))
                    .child(icon(gpui_kit_assets::IconName::Columns2, split)),
            )
            .child(
                Button::new("actions-toggle-hidden")
                    .ghost()
                    .with_size(Size::Small)
                    .w(px(36.))
                    .h(px(36.))
                    .rounded_full()
                    .tooltip("Toggle hidden files")
                    .selected(hidden)
                    .toggled(hidden)
                    .when(hidden, |button| button.bg(tokens.colors.selection))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.toggle_hidden(cx);
                    }))
                    .child(icon(gpui_kit_assets::IconName::EyeOff, hidden)),
            ),
        )
    }

    fn render_right_resize_handle(
        &mut self,
        tokens: &gpui_component::SemanticThemeTokens,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let unit = tokens.spacing.xxl;
        div()
            .id("stoa-right-resize-handle")
            .absolute()
            .left_0()
            .top_0()
            .bottom_0()
            .w(px(6.))
            .cursor_col_resize()
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                if event.click_count() != 2 {
                    return;
                }
                let mut snapshot = this.settings.snapshot();
                let default = SettingsSnapshot::default().preview_width;
                if snapshot.preview_width == default {
                    return;
                }
                snapshot.preview_width = default;
                this.settings.update(snapshot);
                let applied = this.settings.snapshot();
                this.preview.update(cx, |preview, cx| {
                    preview.apply_settings(
                        applied.preview_mode,
                        applied.preview_width,
                        applied.show_folder_thumbnails,
                        cx,
                    )
                });
                this.settings.queue_write(cx.background_executor());
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this: &mut Self, event: &MouseDownEvent, _, _| {
                    this.right_resize = Some(RightResizeGesture {
                        start_x: event.position.x,
                        start_width: this.settings.snapshot().preview_width,
                    });
                }),
            )
            .on_drag(RightResizeDrag, |_, _, _, app| app.new(|_| Empty))
            .on_drag_move(cx.listener(
                move |this: &mut Self, event: &DragMoveEvent<RightResizeDrag>, _, cx| {
                    let Some(gesture) = this.right_resize else {
                        return;
                    };
                    let before = this.settings.snapshot().preview_width;
                    let mut snapshot = this.settings.snapshot();
                    snapshot.preview_width =
                        gesture.start_width - (event.event.position.x - gesture.start_x) / unit;
                    this.settings.update(snapshot);
                    let applied = this.settings.snapshot();
                    if applied.preview_width == before {
                        return;
                    }
                    this.preview.update(cx, |preview, cx| {
                        preview.apply_settings(
                            applied.preview_mode,
                            applied.preview_width,
                            applied.show_folder_thumbnails,
                            cx,
                        )
                    });
                    this.settings.queue_write(cx.background_executor());
                    cx.notify();
                },
            ))
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = std::rc::Rc::new(stoa_app::theme::semantic_tokens(cx));
        let preview_visible = self.preview.read(cx).visible();
        let right_steps = self.preview.read(cx).width_steps();
        let right_open = self.operations_open || preview_visible;
        self.sync_sidebar_auto_collapse(window, &tokens, right_open.then_some(right_steps));
        let right_width = tokens.spacing.xxl * right_steps;
        let grid = self.settings.snapshot().view_mode == ViewMode::Grid;
        let right_panel = if right_open {
            let panel: AnyElement = if self.operations_open {
                self.operations_view.clone().into_any_element()
            } else {
                self.preview.clone().into_any_element()
            };
            let handle = self.render_right_resize_handle(&tokens, cx);
            Some(
                div()
                    .id("stoa-right-panel")
                    .relative()
                    .w(right_width)
                    .flex_shrink_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .child(panel)
                    .child(handle),
            )
        } else {
            None
        };

        let root = div()
            .id("stoa-root")
            .relative()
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
                        this.report(MessageKind::Warning, "Select an item to open", cx);
                        return;
                    }
                    this.launch_open_with(action.desktop_entry.clone(), paths, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, action: &actions::ExtensionAction, _, cx| {
                    let paths = this.absolute_paths(this.selected_paths(cx), cx);
                    if paths.is_empty() {
                        this.report(MessageKind::Warning, "Select items first", cx);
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
                        this.report(MessageKind::Warning, "Select a file to open", cx);
                        return;
                    };
                    let apps =
                        open_with::apps_for_entries(std::slice::from_ref(&entry), Some(&entry));
                    let Some(app) = apps.get(1) else {
                        this.report(MessageKind::Warning, "No second application is available", cx);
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
                cx.listener(|this: &mut Self, _: &actions::OpenDiskCleanup, window, cx| {
                    this.open_disk_cleanup(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::Refresh, _, cx| {
                    this.list.update(cx, |list, cx| list.refresh(cx));
                    this.sync_entries(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::GlobalSearch, window, cx| {
                    if this.operations_open {
                        this.operations_open = false;
                        cx.notify();
                    }
                    let dir = this.current_dir(cx);
                    let snap = this.settings.snapshot();
                    let options = stoa_app::global_search::SearchOptions {
                        skip_heavy_dirs: snap.search_skip_heavy_dirs,
                        skip_hidden: snap.search_skip_hidden,
                    };
                    let weak_open = cx.entity().downgrade();
                    let weak_close = weak_open.clone();
                    let handle = this.window;
                    this.preview.update(cx, |preview, cx| {
                        preview.show_global_search(
                            dir,
                            options,
                            window,
                            cx,
                            move |path, _, app_cx| {
                                let target_dir = if path.is_dir() {
                                    path.clone()
                                } else {
                                    path.parent().map(Path::to_path_buf).unwrap_or(path)
                                };
                                defer_with_window(
                                    app_cx,
                                    handle,
                                    weak_open.clone(),
                                    move |this, window, cx| {
                                        this.open_path_deferred(target_dir, true, cx);
                                        this.focus_list(window, cx);
                                    },
                                );
                            },
                            move |app_cx| {
                                defer_with_window(
                                    app_cx,
                                    handle,
                                    weak_close.clone(),
                                    |this, window, cx| {
                                        this.focus_list(window, cx);
                                    },
                                );
                            },
                        );
                    });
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
            .on_action(cx.listener(
                |this: &mut Self, _: &actions::CopyLocation, _, cx| {
                    let paths = this.absolute_paths(this.selected_paths(cx), cx);
                    let targets = if paths.is_empty() {
                        vec![this.current_dir(cx)]
                    } else {
                        paths
                    };
                    let text = targets
                        .iter()
                        .map(|path| path.to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("\n");
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    this.report(MessageKind::Success, "Copied location", cx);
                },
            ))
            .on_action(cx.listener(
                |this: &mut Self, _: &actions::Duplicate, window, cx| {
                    this.duplicate_selection(window, cx);
                },
            ))
            .on_action(cx.listener(|this: &mut Self, _: &actions::Cut, _, cx| {
                this.copy_selection(true, cx);
            }))
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::Paste, window, cx| {
                    this.paste(window, cx);
                }),
            )
            .on_action(cx.listener(
                |this: &mut Self, _: &actions::PasteIntoFolder, _, cx| {
                    let Some(entry) = this.primary_entry(cx).filter(Entry::is_dir) else {
                        this.report(MessageKind::Warning, "Select a folder to paste into", cx);
                        return;
                    };
                    this.paste_into(entry.path, cx);
                },
            ))
            .on_action(cx.listener(
                |this: &mut Self, _: &actions::OpenInNewTab, window, cx| {
                    let Some(entry) = this.primary_entry(cx).filter(Entry::is_dir) else {
                        this.report(MessageKind::Warning, "Select a folder to open", cx);
                        return;
                    };
                    this.open_path_in_new_tab(entry.path, window, cx);
                },
            ))
            .on_action(cx.listener(
                |this: &mut Self, _: &actions::ExtractArchive, window, cx| {
                    let Some(entry) = this
                        .primary_entry(cx)
                        .filter(|entry| !entry.is_dir() && stoa_app::archive::is_archive(&entry.path))
                    else {
                        this.report(MessageKind::Warning, "Select an archive to extract", cx);
                        return;
                    };
                    if this.operations_open {
                        this.operations_open = false;
                        cx.notify();
                    }
                    let weak = cx.entity().downgrade();
                    let window_handle = this.window;
                    this.preview.update(cx, |preview, cx| {
                        preview.show_archive(entry.path, window, cx, move |app_cx| {
                            defer_with_window(app_cx, window_handle, weak.clone(), |this, window, cx| {
                                this.focus_list(window, cx);
                            });
                        });
                    });
                },
            ))
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::Trash, window, cx| {
                    let paths = this.absolute_paths(this.selected_paths(cx), cx);
                    if paths.is_empty() {
                        this.report(MessageKind::Warning, "Select items to trash", cx);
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
                    this.toggle_hidden(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ToggleIcons, _, cx| {
                    this.mutate_setting(cx, |s| s.show_icons = !s.show_icons);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ToggleThumbnails, _, cx| {
                    this.mutate_setting(cx, |s| s.show_thumbnails = !s.show_thumbnails);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ToggleFolderThumbnails, _, cx| {
                    this.mutate_setting(cx, |s| {
                        s.show_folder_thumbnails = !s.show_folder_thumbnails
                    });
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ToggleStatusBar, _, cx| {
                    this.mutate_setting(cx, |s| s.show_status_bar = !s.show_status_bar);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ToggleBreadcrumbs, _, cx| {
                    this.mutate_setting(cx, |s| {
                        s.always_show_breadcrumbs = !s.always_show_breadcrumbs
                    });
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ToggleReducedMotion, _, cx| {
                    this.mutate_setting(cx, |s| s.reduced_motion = !s.reduced_motion);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ToggleOperations, _, cx| {
                    this.toggle_operations(cx);
                }),
            )
            .on_action(cx.listener(|this: &mut Self, _: &actions::ZoomIn, _, cx| {
                this.mutate_setting(cx, |s| *s.active_scale_mut() += 0.1);
            }))
            .on_action(cx.listener(|this: &mut Self, _: &actions::ZoomOut, _, cx| {
                this.mutate_setting(cx, |s| *s.active_scale_mut() -= 0.1);
            }))
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ResetZoom, _, cx| {
                    this.mutate_setting(cx, |s| *s.active_scale_mut() = 1.0);
                }),
            )
            .on_action(cx.listener(|this: &mut Self, _: &actions::GoHome, _, cx| {
                this.navigate_opt_dir(dirs::home_dir(), "Home", cx);
            }))
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::GoDesktop, _, cx| {
                    this.navigate_opt_dir(dirs::desktop_dir(), "Desktop", cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::GoDocuments, _, cx| {
                    this.navigate_opt_dir(dirs::document_dir(), "Documents", cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::GoDownloads, _, cx| {
                    this.navigate_opt_dir(dirs::download_dir(), "Downloads", cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::GoPictures, _, cx| {
                    this.navigate_opt_dir(dirs::picture_dir(), "Pictures", cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::GoVideos, _, cx| {
                    this.navigate_opt_dir(dirs::video_dir(), "Videos", cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::GoMusic, _, cx| {
                    this.navigate_opt_dir(dirs::audio_dir(), "Music", cx);
                }),
            )
            .on_action(cx.listener(|this: &mut Self, _: &actions::GoTrash, _, cx| {
                let trash = dirs::data_local_dir().map(|d| d.join("Trash/files"));
                this.navigate_opt_dir(trash, "Trash", cx);
            }))
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ClearSelection, _, cx| {
                    this.list.update(cx, |list, cx| list.clear_selection(cx));
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::CopyFileNames, _, cx| {
                    let names: Vec<String> = this
                        .list
                        .read(cx)
                        .selected_entries()
                        .into_iter()
                        .map(|entry| entry.name.to_string_lossy().into_owned())
                        .collect();
                    if names.is_empty() {
                        this.report(MessageKind::Warning, "Select items to copy names", cx);
                        return;
                    }
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(names.join("\n")));
                    this.report(MessageKind::Success, "Copied file names", cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::TogglePreview, _, cx| {
                    if this.operations_open {
                        this.operations_open = false;
                        cx.notify();
                        return;
                    }
                    if let Some(message) = this.preview.update(cx, |preview, cx| preview.toggle(cx))
                    {
                        this.report(MessageKind::Info, message, cx);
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
                cx.listener(|this: &mut Self, _: &actions::ReopenTab, _window, _cx| {
                    this.tabs.reopen_last_closed();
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
                cx.listener(|this: &mut Self, _: &actions::ToggleSplit, _, cx| {
                    this.toggle_split(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::SplitHorizontal, _, cx| {
                    this.split_pane(stoa_app::tabs::SplitAxis::Horizontal, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::SplitVertical, _, cx| {
                    this.split_pane(stoa_app::tabs::SplitAxis::Vertical, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ClosePane, _, cx| {
                    this.close_active_pane(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::FocusPaneLeft, _, cx| {
                    this.focus_pane_direction(stoa_app::tabs::PaneDirection::Left, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::FocusPaneRight, _, cx| {
                    this.focus_pane_direction(stoa_app::tabs::PaneDirection::Right, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::FocusPaneUp, _, cx| {
                    this.focus_pane_direction(stoa_app::tabs::PaneDirection::Up, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::FocusPaneDown, _, cx| {
                    this.focus_pane_direction(stoa_app::tabs::PaneDirection::Down, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ResizePaneLeft, _, cx| {
                    this.resize_active_pane(stoa_app::tabs::PaneDirection::Left, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ResizePaneRight, _, cx| {
                    this.resize_active_pane(stoa_app::tabs::PaneDirection::Right, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ResizePaneUp, _, cx| {
                    this.resize_active_pane(stoa_app::tabs::PaneDirection::Up, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ResizePaneDown, _, cx| {
                    this.resize_active_pane(stoa_app::tabs::PaneDirection::Down, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ToggleZoomPane, _, cx| {
                    this.toggle_zoom_pane(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ToggleCommandPalette, window, cx| {
                    this.command_palette_open = !this.command_palette_open;
                    if this.command_palette_open {
                        let shortcuts: Vec<(&'static str, String)> = {
                            let keymap = this.keymap_service.read(cx);
                            stoa_app::actions::ACTION_NAMES
                                .iter()
                                .copied()
                                .filter_map(|name| {
                                    keymap
                                        .shortcut_label(
                                            name,
                                            stoa_app::keymap::KeymapContext::Global,
                                        )
                                        .map(|label| (name, label.to_string()))
                                })
                                .collect()
                        };
                        this.command_palette.update(cx, |palette, cx| {
                            palette.refresh_shortcuts(|name| {
                                shortcuts
                                    .iter()
                                    .find(|(n, _)| *n == name)
                                    .map(|(_, s)| s.clone())
                            });
                            palette.focus_input(window, cx);
                        });
                        let task_ctx = stoa_app::tasks::TaskContext {
                            dir: this.current_dir(cx),
                            selected: this.absolute_paths(this.selected_paths(cx), cx),
                        };
                        let palette_weak = this.command_palette.downgrade();
                        let ws_weak = cx.entity().downgrade();
                        cx.spawn(async move |_, cx| {
                            let result = cx
                                .background_executor()
                                .spawn(async move {
                                    stoa_app::tasks::load_tasks_for_context(&task_ctx)
                                })
                                .await;
                            match result {
                                Ok(tasks) => {
                                    let _ = palette_weak.update(cx, |palette, cx| {
                                        palette.set_tasks(tasks, cx);
                                    });
                                }
                                Err(error) => {
                                    let _ = ws_weak.update(cx, |this, cx| {
                                        this.report(MessageKind::Warning, error, cx);
                                    });
                                }
                            }
                        })
                        .detach();
                    } else {
                        this.focus_list(window, cx);
                    }
                    cx.notify();
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ShowSettings, window, cx| {
                    this.open_settings(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::ShowKeybindings, window, cx| {
                    this.open_keybindings(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::TogglePeekModal, window, cx| {
                    this.toggle_peek_modal(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::OpenConverter, window, cx| {
                    this.open_converter(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, action: &actions::ConvertTo, _, cx| {
                    this.quick_convert_selection(&action.target_id, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::OpenBatchRename, window, cx| {
                    this.open_tools(stoa_app::tools_view::ToolTab::BatchRename, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::OpenDuplicateFinder, window, cx| {
                    this.open_tools(stoa_app::tools_view::ToolTab::Duplicates, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::OpenAutoOrganize, window, cx| {
                    this.open_tools(stoa_app::tools_view::ToolTab::AutoOrganize, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::CompareSplitPanes, _, cx| {
                    this.compare_split_panes(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::CopyShellPath, _, cx| {
                    this.copy_shell_path(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::CompressSelection, _, cx| {
                    this.compress_selection(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::CreateSymlink, _, cx| {
                    this.create_symlink_for_selection(cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::OpenProperties, _, cx| {
                    if this.operations_open {
                        this.operations_open = false;
                        cx.notify();
                    }
                    if let Some(message) = this.preview.update(cx, |preview, cx| preview.show(cx)) {
                        this.report(MessageKind::Info, message, cx);
                    }
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::OpenTerminal, _, cx| {
                    let dir = this
                        .primary_entry(cx)
                        .filter(Entry::is_dir)
                        .map(|entry| entry.path)
                        .unwrap_or_else(|| this.current_dir(cx));
                    let weak = cx.entity().downgrade();
                    cx.spawn(async move |_, cx| {
                        let result = cx
                            .background_executor()
                            .spawn(async move { crate::platform::open_terminal(&dir) })
                            .await;
                        if let Err(error) = result {
                            let _ = weak.update(cx, |this, cx| this.report_error(&error, cx));
                        }
                    })
                    .detach();
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _: &actions::PinFolder, _, cx| {
                    let Some(entry) = this.primary_entry(cx).filter(Entry::is_dir) else {
                        this.report(MessageKind::Warning, "Select a folder to pin", cx);
                        return;
                    };
                    this.pin_folder(entry.path, cx);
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
                cx.listener(|this: &mut Self, _: &actions::PinCurrentFolder, _, cx| {
                    this.pin_current(cx);
                }),
            )
            .child(
                div()
                    .id("stoa-workspace")
                    .size_full()
                    .flex()
                    .child(self.render_actions_strip(&tokens, cx))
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
                                    .relative()
                                    .flex_1()
                                    .min_h_0()
                                    .flex()
                                    .flex_col()
                                    .child({
                                        let active_tab = self.tabs.active();
                                        let split = active_tab.split() && !active_tab.zoomed();
                                        let (axis, ratio_bp) = match active_tab.layout() {
                                            stoa_app::tabs::LayoutNode::Split {
                                                axis,
                                                ratio_bp,
                                                ..
                                            } => (*axis, *ratio_bp),
                                            stoa_app::tabs::LayoutNode::Leaf(_) => {
                                                (stoa_app::tabs::SplitAxis::Horizontal, 5000)
                                            }
                                        };
                                        let vertical =
                                            split && axis == stoa_app::tabs::SplitAxis::Vertical;
                                        let mut content = div()
                                            .id("stoa-content-stack")
                                            .flex_1()
                                            .min_h_0()
                                            .flex()
                                            .when(vertical, |el| el.flex_col());
                                        let pane_indices: [usize; 2] = if active_tab.zoomed() {
                                            [self.active_pane, self.active_pane]
                                        } else {
                                            [0, 1]
                                        };
                                        let pane_count = if split { 2 } else { 1 };
                                        for slot in 0..pane_count {
                                            let pane = pane_indices[slot];
                                            let pane_list = self.panes[pane].list.clone();
                                            let pane_filter = self.panes[pane].filter.clone();
                                            let area_id: gpui::ElementId = if pane == 0 {
                                                gpui::ElementId::Name(SharedString::new_static(
                                                    "stoa-list-area",
                                                ))
                                            } else {
                                                gpui::ElementId::Name(SharedString::from(format!(
                                                    "stoa-list-area-{pane}"
                                                )))
                                            };
                                            let slot_id: gpui::ElementId = if pane == 0 {
                                                gpui::ElementId::Name(SharedString::new_static(
                                                    "stoa-list-slot",
                                                ))
                                            } else {
                                                gpui::ElementId::Name(SharedString::from(format!(
                                                    "stoa-list-slot-{pane}"
                                                )))
                                            };
                                            let filter_id: gpui::ElementId = if pane == 0 {
                                                gpui::ElementId::Name(SharedString::new_static(
                                                    "stoa-filter",
                                                ))
                                            } else {
                                                gpui::ElementId::Name(SharedString::from(format!(
                                                    "stoa-filter-{pane}"
                                                )))
                                            };
                                            let flex_weight = if split {
                                                if slot == 0 {
                                                    ratio_bp as f32 / 100.0
                                                } else {
                                                    (10_000 - ratio_bp) as f32 / 100.0
                                                }
                                            } else {
                                                1.0
                                            };
                                            let mut pane_area = div()
                                                .id(area_id)
                                                .relative()
                                                .flex_grow(flex_weight)
                                                .flex_basis(px(0.))
                                                .min_w_0()
                                                .min_h_0()
                                                .flex()
                                                .flex_col()
                                                .when(grid, |area| area.p(tokens.spacing.md));
                                            if slot == 1 {
                                                pane_area = if vertical {
                                                    pane_area
                                                        .border_t(tokens.spacing.hairline)
                                                        .border_color(tokens.colors.border)
                                                } else {
                                                    pane_area
                                                        .border_l(tokens.spacing.hairline)
                                                        .border_color(tokens.colors.border)
                                                };
                                            }
                                            let width_list = pane_list.clone();
                                            let width_tokens = tokens.clone();
                                            pane_area = pane_area
                                                .child(
                                                    div()
                                                        .id(slot_id)
                                                        .relative()
                                                        .flex_1()
                                                        .min_h_0()
                                                        .child(
                                                            // Measured before the list child paints so
                                                            // Grid column sync uses this frame's width.
                                                            gpui::canvas(
                                                                move |bounds, _, cx| {
                                                                    width_list.update(
                                                                        cx,
                                                                        |list, _| {
                                                                            list.set_content_width(
                                                                                bounds.size.width,
                                                                                &width_tokens,
                                                                            );
                                                                        },
                                                                    );
                                                                },
                                                                |_, _, _, _| {},
                                                            )
                                                            .absolute()
                                                            .inset_0(),
                                                        )
                                                        .child(pane_list),
                                                )
                                                .child(
                                                    div()
                                                        .id(filter_id)
                                                        .absolute()
                                                        .top(tokens.spacing.xs)
                                                        .right(tokens.spacing.md)
                                                        .w(px(320.))
                                                        .child(pane_filter),
                                                );
                                            content = content.child(pane_area);
                                        }
                                        content
                                    })
                                    .when(self.settings.snapshot().show_status_bar, |stack| {
                                        stack.child(
                                            div()
                                                .id("stoa-status")
                                                .absolute()
                                                .bottom(tokens.spacing.md)
                                                .left(tokens.spacing.md)
                                                .child(self.status.clone()),
                                        )
                                    }),
                            ),
                    )
                    .when_some(right_panel, |row, panel| row.child(panel)),
            )
            .child(self.toasts.clone())
            .when(self.command_palette_open, |root| {
                root.child(self.command_palette.clone())
            })
            .when_some(self.peek_modal.clone(), |root, modal| root.child(modal));

        root
    }
}
