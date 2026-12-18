use super::*;

impl Workspace {
    pub(super) fn begin_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename.is_some() {
            return;
        }
        let (entries, focused) = {
            let list = self.list.read(cx);
            (list.selected_entries(), list.focused_entry().cloned())
        };
        if entries.len() > 1 {
            self.begin_batch_rename(entries, window, cx);
            return;
        }
        let Some(entry) = focused.or_else(|| entries.into_iter().next()) else {
            self.report(&"Select an item to rename", cx);
            return;
        };
        let source = entry.path;
        let is_dir = entry.is_dir();
        let validate_runner = self.runner.clone();
        let validate_source = source.clone();
        let this = cx.entity().downgrade();
        let window_handle = self.window;
        let commit_this = this.clone();
        let commit_source = source.clone();
        let cancel_this = this;
        let view = cx.new(|cx| {
            NameDialog::new_rename_with_token(
                source,
                is_dir,
                window,
                cx,
                move |target| validate_runner.check_rename(&validate_source, target),
                move |token: NameDialogToken, target, _, app| {
                    let this = commit_this.clone();
                    let source = commit_source.clone();
                    defer_with_window(app, window_handle, this, move |this, window, cx| {
                        if this.rename.as_ref().map(|dialog| dialog.read(cx).token()) != Some(token)
                        {
                            return;
                        }
                        this.rename = None;
                        this.focus_list(window, cx);
                        this.enqueue_operation(
                            Operation::Rename {
                                from: source,
                                to: target,
                            },
                            window,
                            cx,
                        );
                    });
                },
                move |_, app| {
                    let this = cancel_this.clone();
                    defer_with_window(app, window_handle, this, |this, window, cx| {
                        this.rename = None;
                        this.focus_list(window, cx);
                        cx.notify();
                    });
                },
            )
        });
        self.rename = Some(view);
        cx.notify();
    }

    fn begin_batch_rename(
        &mut self,
        entries: Vec<Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items: Vec<(PathBuf, bool)> = entries
            .into_iter()
            .map(|entry| (entry.path, entry.is_dir()))
            .collect();
        let validate_runner = self.runner.clone();
        let this = cx.entity().downgrade();
        let window_handle = self.window;
        let commit_this = this.clone();
        let cancel_this = this;
        let view = cx.new(|cx| {
            NameDialog::new_batch_with_token(
                items,
                window,
                cx,
                move |replacements| {
                    for (from, to) in replacements {
                        validate_runner.check_rename(from, to)?;
                    }
                    Ok(())
                },
                move |token: NameDialogToken, replacements, _, app| {
                    let this = commit_this.clone();
                    defer_with_window(app, window_handle, this, move |this, window, cx| {
                        if this.rename.as_ref().map(|dialog| dialog.read(cx).token()) != Some(token)
                        {
                            return;
                        }
                        this.rename = None;
                        this.focus_list(window, cx);
                        for (from, to) in replacements {
                            this.enqueue_operation(
                                Operation::Rename { from, to },
                                window,
                                cx,
                            );
                        }
                    });
                },
                move |_, app| {
                    let this = cancel_this.clone();
                    defer_with_window(app, window_handle, this, |this, window, cx| {
                        this.rename = None;
                        this.focus_list(window, cx);
                        cx.notify();
                    });
                },
            )
        });
        self.rename = Some(view);
        cx.notify();
    }

    pub(super) fn begin_create_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename.is_some() {
            return;
        }
        let parent = self.current_dir(cx);
        let validate_runner = self.runner.clone();
        let this = cx.entity().downgrade();
        let window_handle = self.window;
        let commit_this = this.clone();
        let cancel_this = this;
        let view = cx.new(|cx| {
            NameDialog::new_create_with_token(
                parent,
                window,
                cx,
                move |target| validate_runner.check_create(target),
                move |token: NameDialogToken, path, _, app| {
                    let this = commit_this.clone();
                    defer_with_window(app, window_handle, this, move |this, window, cx| {
                        if this.rename.as_ref().map(|dialog| dialog.read(cx).token()) != Some(token)
                        {
                            return;
                        }
                        this.rename = None;
                        this.focus_list(window, cx);
                        this.enqueue_operation(Operation::CreateFolder { path }, window, cx);
                    });
                },
                move |_, app| {
                    let this = cancel_this.clone();
                    defer_with_window(app, window_handle, this, |this, window, cx| {
                        this.rename = None;
                        this.focus_list(window, cx);
                        cx.notify();
                    });
                },
            )
        });
        self.rename = Some(view);
        cx.notify();
    }

    pub(super) fn begin_create_from_template(
        &mut self,
        template: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.rename.is_some() {
            return;
        }
        let Some(template_name) = template.file_name().map(|name| name.to_os_string()) else {
            self.report(&"Template has no file name", cx);
            return;
        };
        let parent = self.current_dir(cx);
        let validate_runner = self.runner.clone();
        let this = cx.entity().downgrade();
        let window_handle = self.window;
        let commit_this = this.clone();
        let commit_template = template;
        let cancel_this = this;
        let view = cx.new(|cx| {
            NameDialog::new_create_from_template(
                parent,
                template_name,
                window,
                cx,
                move |target| validate_runner.check_create(target),
                move |token: NameDialogToken, path, _, app| {
                    let this = commit_this.clone();
                    let template = commit_template.clone();
                    defer_with_window(app, window_handle, this, move |this, window, cx| {
                        if this.rename.as_ref().map(|dialog| dialog.read(cx).token()) != Some(token)
                        {
                            return;
                        }
                        this.rename = None;
                        this.focus_list(window, cx);
                        this.enqueue_operation(
                            Operation::Copy {
                                from: template,
                                to: path,
                            },
                            window,
                            cx,
                        );
                    });
                },
                move |_, app| {
                    let this = cancel_this.clone();
                    defer_with_window(app, window_handle, this, |this, window, cx| {
                        this.rename = None;
                        this.focus_list(window, cx);
                        cx.notify();
                    });
                },
            )
        });
        self.rename = Some(view);
        cx.notify();
    }

    pub(super) fn hydrate_settings(&mut self, restore_paths: bool, cx: &mut Context<Self>) {
        let settings_path = SettingsStore::default_path();
        let memory_path = PathMemory::default_path();
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let (snapshot, remembered) = cx
                .background_executor()
                .spawn(async move {
                    let snapshot = SettingsStore::read_snapshot(&settings_path);
                    let remembered = if restore_paths && snapshot.remember_paths {
                        PathMemory::read(&memory_path).map(|mut state| {
                            state.back.retain(|path| path.is_dir());
                            state.forward.retain(|path| path.is_dir());
                            state
                        })
                    } else {
                        None
                    };
                    (snapshot, remembered)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this.settings.is_dirty() && snapshot != SettingsSnapshot::default() {
                    this.settings.update(snapshot);
                    this.apply_visual_settings(snapshot, cx);
                }
                if let Some(state) = remembered
                    && this.navigation_epoch == 0
                    && this.settings.snapshot().remember_paths
                {
                    this.restore_path_history(state, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn apply_visual_settings(
        &mut self,
        snapshot: SettingsSnapshot,
        cx: &mut Context<Self>,
    ) {
        let display = DisplayOptions::new(
            snapshot.show_icons,
            snapshot.show_thumbnails,
            snapshot.icon_size_scale(),
            snapshot.view_mode,
        );
        self.list
            .update(cx, |list, cx| list.set_display_options(display, cx));
        self.list
            .update(cx, |list, cx| list.set_show_hidden(snapshot.show_hidden, cx));
        self.nav.update(cx, |nav, cx| {
            nav.set_view_mode(snapshot.view_mode, cx);
            nav.set_always_show_breadcrumbs(snapshot.always_show_breadcrumbs, cx);
        });
        self.preview.update(cx, |preview, cx| {
            preview.apply_settings(snapshot.preview_mode, snapshot.preview_width, cx)
        });
    }

    pub(super) fn apply_settings(&mut self, snapshot: SettingsSnapshot, cx: &mut Context<Self>) {
        self.apply_visual_settings(snapshot, cx);
        if snapshot.remember_paths {
            self.persist_path_history(true, cx);
        } else {
            self.path_memory.forget(cx.background_executor());
        }
        cx.notify();
    }

    pub(super) fn set_view_mode(&mut self, view_mode: ViewMode, cx: &mut Context<Self>) {
        let mut snapshot = self.settings.snapshot();
        if snapshot.view_mode == view_mode {
            return;
        }
        snapshot.view_mode = view_mode;
        self.settings.update(snapshot);
        self.settings.queue_write(cx.background_executor());
        self.apply_visual_settings(snapshot, cx);
        if let Some(popup) = self.settings_popup.clone() {
            popup.update(cx, |popup, cx| popup.sync_external_view_mode(view_mode, cx));
        }
    }

    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_popup.is_some() {
            return;
        }
        let popup = SettingsPopup::new(self.settings.clone(), window, cx);
        self.subscriptions.push(cx.subscribe(
            &popup,
            |this: &mut Self, _, event: &SettingsEvent, cx| match event {
                SettingsEvent::Changed(snapshot) => this.apply_settings(*snapshot, cx),
                SettingsEvent::Closed => {
                    this.settings_popup = None;
                    let window = this.window;
                    let this = cx.entity().downgrade();
                    defer_with_window(cx, window, this, |this, window, cx| {
                        this.focus_list(window, cx);
                    });
                }
            },
        ));
        self.settings_popup = Some(popup);
        cx.notify();
    }

    pub(super) fn open_properties(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.properties.is_some() {
            return;
        }
        let entries = self.list.read(cx).selected_entries();
        if entries.is_empty() {
            self.report(&"Select items to inspect", cx);
            return;
        }
        let this = cx.entity().downgrade();
        let window_handle = self.window;
        let popup = PropertiesPopup::with_close_callback(entries, window, cx, move |_, app| {
            let this = this.clone();
            defer_with_window(app, window_handle, this, |this, window, cx| {
                this.properties = None;
                this.focus_list(window, cx);
            });
        });
        self.properties = Some(popup);
        cx.notify();
    }

    pub(super) fn open_change_default(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.default_app.is_some() {
            return;
        }
        let Some(entry) = self.primary_entry(cx) else {
            self.report(&"Select a file to change its default app", cx);
            return;
        };
        let Some(mime) = crate::display::mime_from_name(&entry.path) else {
            self.report(&"Cannot determine this file type", cx);
            return;
        };
        let apps = open_with::apps_with_all(open_with::apps_for_entries(
            std::slice::from_ref(&entry),
            Some(&entry),
        ));
        let this = cx.entity().downgrade();
        let window_handle = self.window;
        self.show_app_picker(apps, mime.clone(), window, cx, move |app, app_cx| {
            let desktop = app.desktop_entry.clone();
            let mime = mime.clone();
            defer_with_window(
                app_cx,
                window_handle,
                this.clone(),
                move |this, _window, cx| {
                    this.set_default_app(mime.clone(), desktop.clone(), cx);
                },
            );
        });
    }

    pub(super) fn open_app_chooser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.default_app.is_some() {
            return;
        }
        let paths = self.absolute_paths(self.selected_paths(cx), cx);
        if paths.is_empty() {
            self.report(&"Select an item to open", cx);
            return;
        }
        let focus = self.list.read(cx).focused_entry().cloned();
        let entries: Vec<_> = self.list.read(cx).selected_entries();
        let primary = focus.or_else(|| entries.first().cloned());
        let mime = primary
            .as_ref()
            .and_then(|entry| crate::display::mime_from_name(&entry.path))
            .unwrap_or_else(|| "file".to_owned());
        let apps =
            open_with::apps_with_all(open_with::apps_for_entries(&entries, primary.as_ref()));
        let window_handle = self.window;
        let this = cx.entity().downgrade();
        self.show_app_picker(apps, mime, window, cx, move |app, app_cx| {
            let desktop = app.desktop_entry.clone();
            let paths = paths.clone();
            defer_with_window(
                app_cx,
                window_handle,
                this.clone(),
                move |this, _window, cx| {
                    this.launch_open_with(desktop.clone(), paths.clone(), cx);
                },
            );
        });
    }

    fn show_app_picker(
        &mut self,
        apps: Vec<open_with::App>,
        mime: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_pick: impl Fn(&open_with::App, &mut App) + 'static,
    ) {
        let this = cx.entity().downgrade();
        let window_handle = self.window;
        let popup = AppPicker::new(
            apps,
            mime,
            window,
            cx,
            move |app, _, app_cx| on_pick(app, app_cx),
            move |_, app_cx| {
                defer_with_window(app_cx, window_handle, this.clone(), |this, window, cx| {
                    this.default_app = None;
                    this.focus_list(window, cx);
                });
            },
        );
        self.default_app = Some(popup);
        cx.notify();
    }

    fn set_default_app(&mut self, mime: String, desktop_entry: PathBuf, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { open_with::set_default(&mime, &desktop_entry) })
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => this.report(&"Default application changed", cx),
                Err(error) => this.report(&error, cx),
            });
        })
        .detach();
    }

    pub(super) fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        cx.notify();
    }

    pub(super) fn pin_current(&mut self, cx: &mut Context<Self>) {
        let path = self.current_dir(cx);
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.pin(path.clone(), cx));
        self.report(&"Pinned current folder", cx);
    }

    #[cfg(debug_assertions)]
    pub(super) fn run_delete_smoke(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let root = std::env::temp_dir().join(format!("stoa-delete-smoke-{}", std::process::id()));
        let trash_file = root.join("trash.txt");
        let delete_file = root.join("delete.txt");
        let this = cx.entity().downgrade();
        let window_handle = self.window;
        let setup_root = root.clone();
        let setup_trash = trash_file.clone();
        let setup_delete = delete_file.clone();
        cx.spawn(async move |_, cx| {
            let setup = cx
                .background_executor()
                .spawn(async move {
                    let _ = fs::remove_dir_all(&setup_root);
                    fs::create_dir_all(&setup_root)?;
                    fs::write(&setup_trash, b"trash")?;
                    fs::write(&setup_delete, b"delete")?;
                    Ok::<_, std::io::Error>(())
                })
                .await;
            if let Err(error) = setup {
                eprintln!("STOA_DELETE_SMOKE setup_failed={error}");
                return;
            }
            eprintln!("STOA_DELETE_SMOKE dir={}", root.display());

            let mut trash_waiter = None;
            cx.update(|app| {
                let _ = window_handle.update(app, |_, window, app| {
                    let _ = this.update(app, |this, cx| {
                        this.navigate_to(root, cx);
                        trash_waiter = Some(this.operation_waiter());
                        this.enqueue_operation(
                            Operation::Trash {
                                paths: vec![trash_file.clone()],
                            },
                            window,
                            cx,
                        );
                    });
                });
            });
            let Some(trash_waiter) = trash_waiter else {
                return;
            };
            let _ = trash_waiter.await;
            eprintln!(
                "STOA_DELETE_SMOKE trash_file_exists={}",
                trash_file.exists()
            );

            let delete_probe = delete_file.clone();
            let delete_waiter = cx.update(|app| {
                let mut waiter = None;
                let _ = window_handle.update(app, |_, window, app| {
                    let waiter_slot = &mut waiter;
                    let _ = this.update(app, |this, cx| {
                        let index = this
                            .list
                            .read(cx)
                            .entries()
                            .iter()
                            .position(|entry| entry.path == delete_probe);
                        let Some(index) = index else {
                            eprintln!("STOA_DELETE_SMOKE selection_failed=entry_not_found");
                            return;
                        };
                        this.list
                            .update(cx, |list, cx| list.click_index(index, false, false, cx));
                        *waiter_slot = Some(this.operation_waiter());
                        this.delete_permanently(window, cx);
                    });
                    window.on_next_frame(|window, _| {
                        window.on_next_frame(|window, cx| {
                            window.dispatch_action(Box::new(actions::Confirm), cx);
                        });
                    });
                });
                waiter
            });
            if let Some(delete_waiter) = delete_waiter {
                let _ = delete_waiter.await;
            }
            eprintln!(
                "STOA_DELETE_SMOKE delete_file_exists={}",
                delete_file.exists()
            );
        })
        .detach();
    }

    pub(super) fn delete_permanently(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = self.absolute_paths(self.selected_paths(cx), cx);
        if paths.is_empty() {
            self.report(&"Select items to delete", cx);
            return;
        }
        let this = cx.entity().downgrade();
        let window_handle = self.window;
        let confirm_this = this.clone();
        let cancel_this = this;
        open_delete_confirmation(
            window,
            cx,
            paths,
            move |operation, _, app| {
                let this = confirm_this.clone();
                defer_with_window(app, window_handle, this, move |this, window, cx| {
                    this.enqueue_operation(operation, window, cx);
                });
            },
            move |_, app| {
                let this = cancel_this.clone();
                app.defer(move |app| {
                    let _ = this.update(app, |_this, cx| cx.notify());
                });
            },
        );
    }
}
