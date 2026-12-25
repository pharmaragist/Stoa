use std::ffi::OsString;

use super::*;

impl Workspace {
    pub(super) fn begin_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename.is_some() || self.list.read(cx).is_editing() {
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
            self.report(MessageKind::Warning, "Select an item to rename", cx);
            return;
        };
        let path = entry.path;
        self.list.update(cx, |list, cx| {
            list.begin_inline_rename_path(&path, window, cx)
        });
    }

    fn begin_batch_rename(
        &mut self,
        entries: Vec<Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items: Vec<(PathBuf, bool)> = entries
            .into_iter()
            .map(|entry| {
                let is_dir = entry.is_dir();
                (entry.path, is_dir)
            })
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
                            this.enqueue_operation(Operation::Rename { from, to }, window, cx);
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
        if self.list.read(cx).is_editing() {
            return;
        }
        let parent = self.current_dir(cx);
        let path = self.unique_folder_path(&parent, cx);
        self.pending_inline_rename = Some(path.clone());
        self.enqueue_operation(Operation::CreateFolder { path }, window, cx);
    }

    fn unique_folder_path(&self, parent: &Path, cx: &App) -> PathBuf {
        let existing: std::collections::HashSet<OsString> = self
            .list
            .read(cx)
            .entries()
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        let mut index = 1usize;
        loop {
            let name = if index == 1 {
                OsString::from("New folder")
            } else {
                OsString::from(format!("New folder ({index})"))
            };
            let candidate = parent.join(&name);
            if !existing.contains(&name) && !candidate.exists() {
                return candidate;
            }
            index += 1;
        }
    }

    pub(super) fn begin_create_from_template(
        &mut self,
        template: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.rename.is_some() || self.list.read(cx).is_editing() {
            return;
        }
        let Some(template_name) = template.file_name().map(|name| name.to_os_string()) else {
            self.report(MessageKind::Warning, "Template has no file name", cx);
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
        let display = DisplayOptions::with_folder_thumbnails(
            snapshot.show_icons,
            snapshot.show_thumbnails,
            snapshot.show_folder_thumbnails,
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
            preview.apply_settings(
                snapshot.preview_mode,
                snapshot.preview_width,
                snapshot.show_folder_thumbnails,
                cx,
            )
        });
        self.status
            .update(cx, |status, cx| status.set_enabled(snapshot.show_status_bar, cx));
        stoa_app::theme::set_reduced_motion(cx, snapshot.reduced_motion);
        if !snapshot.auto_collapse_sidebar {
            self.sidebar_narrow = false;
            if self.sidebar_auto_collapsed {
                self.sidebar_open = true;
                self.sidebar_auto_collapsed = false;
                cx.notify();
            }
        }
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
        let handle = self.window;
        let weak = cx.entity().downgrade();
        defer_with_window(cx, handle, weak, |this, window, cx| {
            this.preview
                .update(cx, |preview, cx| preview.sync_settings(window, cx));
        });
    }

    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.operations_open {
            self.operations_open = false;
            cx.notify();
        }
        let settings = self.settings.clone();
        let handle = self.window;
        let weak_change = cx.entity().downgrade();
        let weak_close = weak_change.clone();
        self.preview.update(cx, |preview, cx| {
            preview.show_settings(
                settings,
                window,
                cx,
                move |snapshot, app_cx| {
                    defer_with_window(
                        app_cx,
                        handle,
                        weak_change.clone(),
                        move |this, _, cx| {
                            this.apply_settings(snapshot, cx);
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

    pub(super) fn open_tools(
        &mut self,
        tab: stoa_app::tools_view::ToolTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dir = self.current_dir(cx);
        let selected: Vec<PathBuf> = {
            let list = self.list.read(cx);
            let sel = list.selected_entries();
            if !sel.is_empty() {
                sel.into_iter().map(|e| e.path).collect()
            } else {
                list.entries().iter().map(|e| e.path.clone()).collect()
            }
        };
        if self.operations_open {
            self.operations_open = false;
            cx.notify();
        }
        let handle = self.window;
        let weak_done = cx.entity().downgrade();
        let weak_close = weak_done.clone();
        self.preview.update(cx, |preview, cx| {
            preview.show_tools(
                tab,
                dir,
                selected,
                window,
                cx,
                move |app_cx| {
                    defer_with_window(
                        app_cx,
                        handle,
                        weak_done.clone(),
                        |this, _, cx| {
                            this.list.update(cx, |list, cx| list.refresh(cx));
                            this.sync_entries(cx);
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

    pub(super) fn compare_split_panes(&mut self, cx: &mut Context<Self>) {
        if self.panes.len() < 2 {
            self.report(
                MessageKind::Info,
                "Open split view (Ctrl+\\) to compare two folders",
                cx,
            );
            return;
        }
        let other_idx = if self.active_pane == 0 { 1 } else { 0 };
        let other_map: std::collections::HashMap<std::ffi::OsString, (u64, i64)> =
            self.panes[other_idx]
                .list
                .read(cx)
                .entries()
                .iter()
                .filter_map(|e| {
                    let name = e.path.file_name()?.to_os_string();
                    Some((name, (e.size, e.modified)))
                })
                .collect();

        let mut unique = 0usize;
        let mut different = 0usize;
        let mut diff_paths = Vec::new();
        for entry in self.list.read(cx).entries() {
            let Some(name) = entry.path.file_name() else {
                continue;
            };
            match other_map.get(name) {
                None => {
                    unique += 1;
                    diff_paths.push(entry.path.clone());
                }
                Some(&(other_size, other_mod)) => {
                    if entry.size != other_size || entry.modified > other_mod {
                        different += 1;
                        diff_paths.push(entry.path.clone());
                    }
                }
            }
        }
        if diff_paths.is_empty() {
            self.report(MessageKind::Info, "Both folders match", cx);
        } else {
            self.report(
                MessageKind::Info,
                format!("Diff: {unique} unique, {different} newer/different in active pane"),
                cx,
            );
        }
    }

    pub(super) fn open_keybindings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.operations_open {
            self.operations_open = false;
            cx.notify();
        }
        let handle = self.window;
        let weak_close = cx.entity().downgrade();
        self.preview.update(cx, |preview, cx| {
            preview.show_keybindings(window, cx, move |app_cx| {
                defer_with_window(
                    app_cx,
                    handle,
                    weak_close.clone(),
                    |this, window, cx| {
                        this.focus_list(window, cx);
                    },
                );
            });
        });
    }

    pub(super) fn toggle_peek_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.peek_modal.is_some() {
            self.peek_modal = None;
            self.focus_list(window, cx);
            cx.notify();
            return;
        }
        let Some(entry) = self.primary_entry(cx) else {
            return;
        };
        if entry.is_dir() {
            return;
        }
        let handle = self.window;
        let weak_mod = cx.entity().downgrade();
        let weak_close = weak_mod.clone();
        let modal = cx.new(|cx| {
            stoa_app::peek_modal::PeekModal::new(
                entry.path,
                cx,
                move |app_cx| {
                    defer_with_window(app_cx, handle, weak_mod.clone(), |this, _, cx| {
                        this.list.update(cx, |list, cx| list.refresh(cx));
                        this.sync_entries(cx);
                    });
                },
                move |app_cx| {
                    defer_with_window(app_cx, handle, weak_close.clone(), |this, window, cx| {
                        this.peek_modal = None;
                        this.focus_list(window, cx);
                        cx.notify();
                    });
                },
            )
        });
        modal.update(cx, |m, cx| m.focus_modal(window, cx));
        self.peek_modal = Some(modal);
        cx.notify();
    }

    pub(super) fn quick_convert_selection(&mut self, target_id: &str, cx: &mut Context<Self>) {
        let sources: Vec<PathBuf> = {
            let list = self.list.read(cx);
            let selected = list.selected_entries();
            if !selected.is_empty() {
                selected
                    .into_iter()
                    .filter(|entry| !entry.is_dir())
                    .map(|entry| entry.path)
                    .collect()
            } else if let Some(focused) = list.focused_entry() {
                if !focused.is_dir() {
                    vec![focused.path.clone()]
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            }
        };
        if sources.is_empty() {
            return;
        }
        let tools = stoa_app::converter::ToolAvailability::detect();
        let targets = stoa_app::converter::common_targets(&sources, tools);
        let Some(target) = targets.into_iter().find(|t| t.id == target_id) else {
            self.report(
                MessageKind::Warning,
                format!("Cannot convert selection to {target_id}"),
                cx,
            );
            return;
        };
        let options = stoa_app::converter::ConvertOptions::default();
        let this = cx.entity().downgrade();
        self.report(
            MessageKind::Info,
            format!("Converting to {}…", target.label),
            cx,
        );
        cx.spawn(async move |_, cx| {
            let (ok_count, err_msg) = cx
                .background_executor()
                .spawn(async move {
                    let mut ok = 0usize;
                    let mut first_err: Option<String> = None;
                    for src in sources {
                        match stoa_app::converter::convert_file(&src, target, options, tools) {
                            Ok(_) => ok += 1,
                            Err(err) if first_err.is_none() => first_err = Some(err),
                            Err(_) => {}
                        }
                    }
                    (ok, first_err)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.list.update(cx, |list, cx| list.refresh(cx));
                this.sync_entries(cx);
                if let Some(err) = err_msg {
                    this.report(MessageKind::Warning, err, cx);
                } else {
                    this.report(
                        MessageKind::Info,
                        if ok_count == 1 {
                            format!("Converted to {}", target.label)
                        } else {
                            format!("Converted {ok_count} files to {}", target.label)
                        },
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    pub(super) fn open_converter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sources: Vec<PathBuf> = {
            let list = self.list.read(cx);
            let selected = list.selected_entries();
            if !selected.is_empty() {
                selected
                    .into_iter()
                    .filter(|entry| !entry.is_dir())
                    .map(|entry| entry.path)
                    .collect()
            } else if let Some(focused) = list.focused_entry() {
                if !focused.is_dir() {
                    vec![focused.path.clone()]
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            }
        };
        if sources.is_empty() {
            self.report(MessageKind::Warning, "Select one or more files to convert", cx);
            return;
        }
        if self.operations_open {
            self.operations_open = false;
            cx.notify();
        }
        let handle = self.window;
        let weak_done = cx.entity().downgrade();
        let weak_close = weak_done.clone();
        self.preview.update(cx, |preview, cx| {
            preview.show_converter(
                sources,
                window,
                cx,
                move |app_cx| {
                    defer_with_window(
                        app_cx,
                        handle,
                        weak_done.clone(),
                        |this, _, cx| {
                            this.list.update(cx, |list, cx| list.refresh(cx));
                            this.sync_entries(cx);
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


    pub(super) fn open_change_default(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.primary_entry(cx) else {
            self.report(
                MessageKind::Warning,
                "Select a file to change its default app",
                cx,
            );
            return;
        };
        let Some(mime) = crate::display::mime_from_name(&entry.path) else {
            self.report(MessageKind::Warning, "Cannot determine this file type", cx);
            return;
        };
        let apps = open_with::apps_with_all(open_with::apps_for_entries(
            std::slice::from_ref(&entry),
            Some(&entry),
        ));
        let this = cx.entity().downgrade();
        let window_handle = self.window;
        self.show_app_picker(
            "Default application",
            apps,
            mime.clone(),
            window,
            cx,
            move |app, app_cx| {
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
            },
        );
    }

    pub(super) fn open_app_chooser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = self.absolute_paths(self.selected_paths(cx), cx);
        if paths.is_empty() {
            self.report(MessageKind::Warning, "Select an item to open", cx);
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
        self.show_app_picker("Open with", apps, mime, window, cx, move |app, app_cx| {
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
        title: &'static str,
        apps: Vec<open_with::App>,
        mime: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_pick: impl Fn(&open_with::App, &mut App) + 'static,
    ) {
        if self.operations_open {
            self.operations_open = false;
            cx.notify();
        }
        let this = cx.entity().downgrade();
        let window_handle = self.window;
        self.preview.update(cx, |preview, cx| {
            preview.show_app_picker(title, apps, mime, window, cx, on_pick, move |app_cx| {
                defer_with_window(app_cx, window_handle, this.clone(), |this, window, cx| {
                    this.focus_list(window, cx);
                });
            });
        });
    }

    fn set_default_app(&mut self, mime: String, desktop_entry: PathBuf, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { open_with::set_default(&mime, &desktop_entry) })
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => this.report(MessageKind::Success, "Default application changed", cx),
                Err(error) => this.report_error(&error, cx),
            });
        })
        .detach();
    }

    pub(super) fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        self.sidebar_auto_collapsed = false;
        cx.notify();
    }

    pub(super) fn pin_current(&mut self, cx: &mut Context<Self>) {
        let path = self.current_dir(cx);
        self.pin_folder(path, cx);
    }

    pub(super) fn pin_folder(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.pin(path, cx));
        self.report(MessageKind::Success, "Added to Places", cx);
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
            self.report(MessageKind::Warning, "Select items to delete", cx);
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
