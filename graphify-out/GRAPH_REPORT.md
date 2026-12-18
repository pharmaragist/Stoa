# Graph Report - Stoa  (2026-12-14)

## Corpus Check
- 107 files · ~104,139 words
- Verdict: corpus is large enough that graph structure adds value.

## Summary
- 3175 nodes · 8743 edges · 129 communities (102 shown, 27 thin omitted)
- Extraction: 94% EXTRACTED · 6% INFERRED · 0% AMBIGUOUS · INFERRED: 513 edges (avg confidence: 0.82)
- Token cost: 0 input · 0 output

## Community Hubs (Navigation)
- File Operations Common
- Dialog State & Rename Tests
- Settings Store & Popup
- Workspace Drag Payloads
- Core Filesystem Tests
- Benchmark Harness
- Core Backend API
- Clipboard Operations
- Thumbnail Cache
- Benchmark Profiling
- Conflict Operation Runner
- System Icon Assets
- Theme Token Application
- Filter Bar View
- App Dialog Views
- IO Error & Cancel
- Entry Listing & Selection
- Dialog Planning Tests
- App Shell Services
- Theme Token Merge
- Popup Menu Elements
- Keymap Bindings
- Core Runtime Primitives
- Status Bar View
- Path Matching Utilities
- Entry Listing & Selection
- List Virtualization & Row Cache
- M3 Motion Tokens
- Copy/Move Planning
- Theme Watch Signals
- File List Controller Actions
- Theme Loading & Install
- Dialog State & Files
- Settings Form Controls
- Keymap Tests
- Navigation Commands
- Local Backend
- Sidebar Drives & Gestures
- Sidebar View State
- Keymap Service
- Nav Bar View
- Cancellation Registry
- List Controller
- Directory Watch
- Open With Launching
- Workspace Settings Apply
- List Display & Icons
- Progress Panel & Sinks
- Sidebar Drives Model
- Nav Controller
- Theme Tests
- Workspace Operation Flow
- Entry Listing & Selection
- Breadcrumbs
- Navigation History
- Undo Stack
- Desktop Entry Parsing
- Visual Monitor Plugin
- Properties Formatting
- Sort Keys & Ordering
- Fake Backend & Plans
- App Module Layout
- Dialog Buttons & Space
- List Rendering & Layout
- Keymap GPU Bindings
- Chrome Actions
- Debounce Utility
- Workspace Sync
- Location Bar History
- Visual Monitor Script
- Context Menu Keymap Bindings
- Listing Apply Pipeline
- Settings Sections
- Theme State
- Filter Controller
- Color TOML Parsing
- Properties Popup
- Sidebar Events
- Filter Ordering
- Architecture Rules & Mandates
- GPUI Practice Decisions
- Drag Band Selection
- KDE Platform Events
- MIME Display Names
- Backend Filtering
- Keymap Service
- Display Options & Grid
- List Columns & Events
- List Cell Rendering
- Sidebar Rows
- File Change Tracking
- Scope & Design Docs
- Path Encoding
- Icon Loading
- Supervisor Verdicts & Gates
- Icon Theme Application
- Watch Tests
- Keymap Parsing
- KDE Icon Cache
- Operation Kinds
- File Operations Common
- Entry Listing & Selection
- Clipboard & Wayland Decisions
- Navigation State
- List Columns & Events
- Theme Watch Signals
- Context Menu Bindings
- Workspace Watch Registration
- Single Source of Truth Rules
- Display Mode Icons
- Navigation Commands
- M3 Motion Tokens
- Scope & Design Docs
- Watch Reload States
- Directory Watch
- Token Role Vocabulary
- Workspace Crates
- Cut Marks & Context Menu
- Code Style Rules
- Scope & Design Docs
- Fixture Generation
- Location Text
- Operation Cancel Flag
- Scope & Design Docs
- Scope & Design Docs

## God Nodes (most connected - your core abstractions)
1. `CoreResult` - 109 edges
2. `Entry` - 103 edges
3. `FileList` - 97 edges
4. `Operation` - 74 edges
5. `ListOptions` - 62 edges
6. `SidebarView` - 54 edges
7. `Plan` - 52 edges
8. `ProgressSink` - 50 edges
9. `Workspace` - 49 edges
10. `call()` - 45 edges

## Surprising Connections (you probably didn't know these)
- `Bundled Logic / One State Owner Rule` --semantically_similar_to--> `Rule 16: One Owner, One Source of Truth, Bundled Logic`  [INFERRED] [semantically similar]
  AGENTS.md → docs/GPUI_PRACTICE.md
- `Stoa Scope Document` --conceptually_related_to--> `Stoa Monogram Logo (Transparent SVG)`  [INFERRED]
  SCOPE.md → assets/icons/logo.svg
- `Stoa Scope Document` --conceptually_related_to--> `Stoa App Icon on Dark Rounded Square`  [INFERRED]
  SCOPE.md → assets/icons/logo_bg.svg
- `Monitor Runs Opt-In, Private, No Zombies` --semantically_similar_to--> `Rule 17: Monitor Is Opt-In, Private, No Zombies`  [INFERRED] [semantically similar]
  AGENTS.md → docs/GPUI_PRACTICE.md
- `Generation Guard for Background Listings` --semantically_similar_to--> `Rule 5: Background IO with Generation Guards`  [INFERRED] [semantically similar]
  DECISIONS.md → docs/GPUI_PRACTICE.md

## Import Cycles
- 1-file cycle: `stoa-core/src/ops/copy_move.rs -> stoa-core/src/ops/copy_move.rs`
- 1-file cycle: `stoa-core/src/local.rs -> stoa-core/src/local.rs`
- 1-file cycle: `stoa-app/src/nav/breadcrumb.rs -> stoa-app/src/nav/breadcrumb.rs`
- 1-file cycle: `stoa-app/src/filter/debounce.rs -> stoa-app/src/filter/debounce.rs`
- 1-file cycle: `stoa-app/src/nav/history.rs -> stoa-app/src/nav/history.rs`
- 1-file cycle: `stoa-app/src/filter/backend.rs -> stoa-app/src/filter/backend.rs`
- 1-file cycle: `stoa-app/src/filter/ordering.rs -> stoa-app/src/filter/ordering.rs`
- 1-file cycle: `stoa-core/src/error.rs -> stoa-core/src/error.rs`
- 1-file cycle: `stoa-core/src/plan/mod.rs -> stoa-core/src/plan/mod.rs`
- 1-file cycle: `stoa-app/src/dialogs/views.rs -> stoa-app/src/dialogs/views.rs`
- 1-file cycle: `stoa-app/src/filter/controller.rs -> stoa-app/src/filter/controller.rs`
- 1-file cycle: `stoa-app/src/list/view.rs -> stoa-app/src/list/view.rs`
- 1-file cycle: `stoa-app/src/list/selection.rs -> stoa-app/src/list/selection.rs`
- 1-file cycle: `stoa-app/src/filter/matching.rs -> stoa-app/src/filter/matching.rs`
- 2-file cycle: `stoa-app/src/keymap/mod.rs -> stoa-app/src/keymap/service.rs -> stoa-app/src/keymap/mod.rs`
- 2-file cycle: `stoa-core/src/api.rs -> stoa-core/src/error.rs -> stoa-core/src/api.rs`

## Hyperedges (group relationships)
- **GPUI Frame-Time Evidence Discipline** — docs_gpui_practice_optimized_builds, docs_gpui_practice_profiler_overlay, docs_gpui_practice_responsiveness_metrics, docs_gpui_practice_v_virtual_list, docs_gpui_practice_render_allocation, docs_gpui_practice_generation_guard, docs_gpui_practice_retained_entities [EXTRACTED 1.00]
- **M0 Open Evidence Blockers** — decisions_m0_no_go, decisions_q1_workaround_ledger, decisions_perf_gate, decisions_strict_wayland_only, decisions_arboard_clipboard, decisions_visual_acceptance_rule [EXTRACTED 1.00]
- **Single-Owner State Consolidation** — decisions_nav_snapshot, decisions_settings_store, decisions_display_module, docs_gpui_practice_one_owner, agents_bundled_logic_rule [INFERRED 0.85]
- **Single-Owner State Consolidation** — docs_style_layout_ownership, docs_style_one_implementation, decisions_settings_store [INFERRED 0.85]

## Communities (129 total, 27 thin omitted)

### Community 0 - "File Operations Common"
Cohesion: 0.06
Nodes (68): cancellation_from_backend_survives_an_empty_window(), empty_window_falls_back_to_backend_entries(), entry(), entry_in(), fake_backend_is_filtered_through_the_narrow_seam(), full_window_still_falls_back_to_backend_entries(), small_directory_is_filtered_from_the_window_with_exact_paths(), stale_directory_reports_the_listing_error() (+60 more)

### Community 1 - "Dialog State & Rename Tests"
Cohesion: 0.05
Nodes (60): cancel_after_commit_keeps_rename_resolved(), cancelled_inline_rename_keeps_exact_name(), conflict(), conflict_copy_rename_keeps_exact_name(), conflict_rename_skips_root_and_empty_paths_but_keeps_non_utf8_bytes(), conflict_rename_with_typed_name_skips_paths_without_a_file_name(), conflict_state_apply_to_all_typed_rename_avoids_duplicate_paths(), conflict_state_rejects_invalid_typed_rename_names() (+52 more)

### Community 2 - "Settings Store & Popup"
Cohesion: 0.06
Nodes (27): APP_ID, clamp_grid_scale(), clamp_list_scale(), clamp_sidebar_width(), CloseCallback, DEFAULT_GRID_ICON_SCALE, DEFAULT_LIST_ICON_SCALE, DEFAULT_SIDEBAR_WIDTH_STEPS (+19 more)

### Community 3 - "Workspace Drag Payloads"
Cohesion: 0.07
Nodes (24): DndController, DndEvent, Drop, DndHoverTarget, Directory, List, DndItem, DndOperation (+16 more)

### Community 4 - "Core Filesystem Tests"
Cohesion: 0.08
Nodes (61): core_error_exposes_the_exact_path_without_parsing_display_text(), CoreError, AlreadyExists, Cancelled, Conflict, CrossDevice, Io, NotFound (+53 more)

### Community 5 - "Benchmark Harness"
Cohesion: 0.06
Nodes (36): Config, FILTER_100K, HELP, KEYPRESS_PROXY, main(), MetricSpec, OPEN_100K, OPEN_10K (+28 more)

### Community 6 - "Core Backend API"
Cohesion: 0.09
Nodes (16): TestBackend, RecordingBackend, CancelledBackend, apply_with_options_is_dispatched_through_the_trait_object(), ApplyOptions, Backend, Invalid, CoreResult (+8 more)

### Community 7 - "Clipboard Operations"
Cohesion: 0.07
Nodes (46): accepts_localhost_and_rejects_remote_hosts(), choose_operation(), Clipboard, conflicting_or_stale_modes_default_to_copy(), COPIED_FILES_MIME, deduplicates_entries_by_exact_bytes(), display_bytes(), drops_stale_and_duplicate_paths_without_rewriting_them() (+38 more)

### Community 8 - "Thumbnail Cache"
Cohesion: 0.07
Nodes (33): cache_dir(), CACHE_TIER, crc32(), encoded_bytes(), FAIL_APP_DIR, ffmpeg_frame(), file_uri(), folder_preview() (+25 more)

### Community 9 - "Benchmark Profiling"
Cohesion: 0.06
Nodes (33): BucketSamples, BUDGET_120HZ, BUDGET_60HZ, build_report(), config(), DEFAULT_DELAY_MS, DEFAULT_RUNS, DEFAULT_WARMUP (+25 more)

### Community 10 - "Conflict Operation Runner"
Cohesion: 0.10
Nodes (34): ApplyOutcome, Cancelled, Done, cancel_raised_during_validation_stops_apply(), canonical_decisions(), copy_plan(), COPY_SUFFIX, decision() (+26 more)

### Community 11 - "System Icon Assets"
Cohesion: 0.04
Nodes (46): desktop_icon(), FALLBACK_SVG, FILE_ARCHIVE_ICON, FILE_AUDIO_ICON, FILE_ICON, FILE_IMAGE_ICON, FILE_PDF_ICON, FILE_QUESTION_ICON (+38 more)

### Community 12 - "Theme Token Application"
Cohesion: 0.09
Nodes (33): apply(), apply_kde_font(), apply_typography(), BORDER_OPACITY, borders_share_one_subdued_ink_and_hairline(), elevation_shadows(), elevation_shadows_map_all_three_levels(), elevation_shadows_tolerate_missing_levels() (+25 more)

### Community 13 - "Filter Bar View"
Cohesion: 0.08
Nodes (5): SelectionSnapshot, entry(), FilterBar, normalized_selection_keeps_a_present_focus(), refreshed_entries_drop_stale_selection_ids()

### Community 14 - "App Dialog Views"
Cohesion: 0.12
Nodes (24): action_listener(), click_listener(), ClickHandler, close_click(), DialogHandler, idempotent_handler(), NameCancel, NameCommitHandler (+16 more)

### Community 15 - "IO Error & Cancel"
Cohesion: 0.12
Nodes (37): CancelHandle, classify_io(), maps_already_exists(), maps_not_found(), maps_permission_denied(), preserves_other_errors(), check_cancel(), collect_steps() (+29 more)

### Community 16 - "Entry Listing & Selection"
Cohesion: 0.11
Nodes (37): EntryKind, Directory, File, Other, Symlink, assert_window_matches(), comparator_is_total_for_odd_names_and_every_sort_key(), compare_entries() (+29 more)

### Community 17 - "Dialog Planning Tests"
Cohesion: 0.07
Nodes (23): DeleteConfirmation, backend_conflicts_are_reported_before_apply(), conflict(), conflict_state_apply_to_all_rename_generates_distinct_names(), conflict_state_apply_to_all_resolves_every_pending_conflict(), conflict_state_cancel_leaves_no_decisions(), conflict_state_rename_requires_a_name(), conflict_state_skip_and_overwrite_choices() (+15 more)

### Community 18 - "App Shell Services"
Cohesion: 0.08
Nodes (7): open_with(), FILTER_INTERVAL, open_window(), PickMode, Any, Directory, Workspace

### Community 19 - "Theme Token Merge"
Cohesion: 0.05
Nodes (33): assert_keys(), BLACK, color_roles_match_the_luciole_vocabulary(), DARK_HOVER, DARK_ON_PRIMARY, DARK_PRIMARY, DARK_PRIMARY_CONTAINER, DARK_SURFACE_CONTAINER_HIGHEST (+25 more)

### Community 20 - "Popup Menu Elements"
Cohesion: 0.08
Nodes (26): action_entry(), build_entries(), empty_templates_and_apps_leave_no_orphan_separator(), MENU_ACTIONS, menu_entries(), menu_item(), MENU_LAYOUT, MenuEntry (+18 more)

### Community 21 - "Keymap Bindings"
Cohesion: 0.10
Nodes (18): BindingSpec, canonical_action_name(), contexts_overlap(), DEFAULT_KEYMAP, key_label(), key_name(), KeymapContext, .ALL (+10 more)

### Community 22 - "Core Runtime Primitives"
Cohesion: 0.09
Nodes (17): applies_a_remembered_order_to_fresh_options(), options(), parse_direction(), parse_key(), read_folders(), remembers_orders_per_exact_folder(), SORT_FILE, SortEntry (+9 more)

### Community 23 - "Status Bar View"
Cohesion: 0.10
Nodes (12): display_error(), error_message(), FreeSpaceProvider, probe_free_space(), selection_totals(), StatusBarElement, StatusSnapshot, StatusView (+4 more)

### Community 24 - "Path Matching Utilities"
Cohesion: 0.11
Nodes (24): agrees_with_lossy_lowercase_substring_reference(), contains_in_name(), empty_query_matches_everything(), entry(), filter_entries(), filtering_a_long_query_with_many_entries_preserves_order(), greek_sigma_folding_stays_character_wise(), incomplete_utf8_tail_is_one_lossy_replacement() (+16 more)

### Community 25 - "Entry Listing & Selection"
Cohesion: 0.14
Nodes (30): additive_band_keeps_the_existing_selection(), arrows_move_and_clamp(), band_selects_exactly_the_given_indices(), ctrl_click_toggles_without_dropping_others(), duplicate_ids_do_not_hijack_extend_anchor(), duplicate_ids_do_not_hijack_reconcile_focus_or_anchor(), duplicate_ids_do_not_hijack_select_all_focus(), empty_entries_are_safe_for_every_operation() (+22 more)

### Community 26 - "List Virtualization & Row Cache"
Cohesion: 0.06
Nodes (10): BAND_BORDER_WIDTH, BAND_DRAG_THRESHOLD, BAND_FILL_OPACITY, CachedRow, CUT_ENTRY_OPACITY, FOLDER_EMBLEM_RATIO, HIDDEN_ENTRY_OPACITY, path_key() (+2 more)

### Community 27 - "M3 Motion Tokens"
Cohesion: 0.11
Nodes (17): rem(), assert_finite(), bundled_numeric_tokens_are_finite(), Elevation, elevation(), ElevationTokens, Hsla, MotionTokens (+9 more)

### Community 28 - "Copy/Move Planning"
Cohesion: 0.18
Nodes (35): assert_no_temps(), BUFFER_SIZE, copy(), copy_cancel_removes_partial_output_and_emits_cancelled(), copy_directory_preserves_symlinks_and_non_utf8_names(), copy_file_reports_progress_and_returns_delete_inverse(), copy_honors_every_step_in_order(), copy_overwrites_existing_destination_when_requested() (+27 more)

### Community 29 - "Theme Watch Signals"
Cohesion: 0.09
Nodes (20): ACTIVE_WATCH, collect_signals(), collect_signals_coalesces_reloads_and_keeps_last_error(), collect_signals_stops_on_stale(), is_current(), register(), register_rejects_a_missing_parent_directory(), relevant() (+12 more)

### Community 31 - "Theme Loading & Install"
Cohesion: 0.13
Nodes (29): App, apply_load(), begin_load(), default_token_path(), init_theme(), init_with_path(), install(), is_current_load() (+21 more)

### Community 32 - "Dialog State & Files"
Cohesion: 0.09
Nodes (13): DIALOG_CONTEXT, DialogState, init(), poison_safe_lock(), ConflictAction, Overwrite, Rename, Skip (+5 more)

### Community 33 - "Settings Form Controls"
Cohesion: 0.13
Nodes (3): AppPicker, CloseCallback, PickCallback

### Community 34 - "Keymap Tests"
Cohesion: 0.06
Nodes (4): DIALOG_CONTEXT, init(), FIRST_KEYMAP, SECOND_KEYMAP

### Community 35 - "Navigation Commands"
Cohesion: 0.07
Nodes (13): define_unit_actions!, NavigateToPath, NewFromTemplate, OpenWith, NavCommand, CancelLocation, ConfirmLocation, GoBack (+5 more)

### Community 36 - "Local Backend"
Cohesion: 0.15
Nodes (17): lock_or_recover(), cross_device_copy_preserves_content_without_rename(), LocalBackend, missing_directory_and_source_are_typed_errors(), non_utf8_copy_uses_temp_then_rename_and_leaves_no_temporaries(), noop(), path_exists(), permission_conflict_is_reported_without_panicking() (+9 more)

### Community 37 - "Sidebar Drives & Gestures"
Cohesion: 0.08
Nodes (17): ANCESTOR_MIN_DEPTH, BUTTON_SIZE, DEFAULT_WIDTH_UNITS, DRIVE_POLL, DRIVE_ROW_HEIGHT, format_size(), HEADING_HEIGHT, LIST_GAP (+9 more)

### Community 38 - "Sidebar View State"
Cohesion: 0.16
Nodes (4): DriveInfo, PillRect, read_drives(), SidebarView

### Community 39 - "Keymap Service"
Cohesion: 0.15
Nodes (8): defaults_safely(), empty_action_and_unknown_context_names_are_inert(), KeymapService, load_is_current(), safe_defaults_preserve_embedded_keymap(), shortcut_labels_safely(), stale_generation_or_path_cannot_be_accepted(), start_watcher()

### Community 40 - "Nav Bar View"
Cohesion: 0.15
Nodes (3): Cycle, guarded(), NavBar

### Community 41 - "Cancellation Registry"
Cohesion: 0.17
Nodes (18): CancelOperation, CancelRegistry, clear_removes_a_pre_start_request_that_was_never_claimed(), clear_waits_for_outstanding_live_handles(), finished_id_stays_finished_until_clear(), is_cancelled(), NoopCancel, OperationId (+10 more)

### Community 42 - "List Controller"
Cohesion: 0.23
Nodes (23): begin_while_active_keeps_original_selection(), changing_directory_resets_filter_and_selection(), clear_cancels_pending_work_and_returns_selection(), clear_returns_empty_snapshot_without_captured_selection(), clear_sanitizes_selection_before_restore(), clear_while_inactive_does_not_change_generation(), context_changes_invalidate_pending_remote_results(), duplicate_remote_result_does_not_replace_results_again() (+15 more)

### Community 43 - "Directory Watch"
Cohesion: 0.15
Nodes (17): arm(), changes(), coalesces_burst_and_deduplicates_paths(), Deadline, DeadlineState, DEBOUNCE, expiry(), guard_is_send_and_missing_path_is_typed() (+9 more)

### Community 44 - "Open With Launching"
Cohesion: 0.15
Nodes (25): all_apps(), App, application_dirs(), apps_for_entries(), apps_with_all(), Candidate, CANDIDATES, data_dirs() (+17 more)

### Community 45 - "Workspace Settings Apply"
Cohesion: 0.21
Nodes (3): mime_from_name(), Workspace, defer_with_window()

### Community 46 - "List Display & Icons"
Cohesion: 0.13
Nodes (25): grid_columns(), grid_columns_fit_the_available_width(), grid_icon_path(), grid_icon_path_for_entry(), GRID_ICON_PATHS, grid_icons_use_the_full_color_only_path_set(), grid_keeps_icons_at_every_allowed_scale(), icon_fallback_survives_thumbnail_precedence() (+17 more)

### Community 47 - "Progress Panel & Sinks"
Cohesion: 0.11
Nodes (8): lock_progress(), progress_sink(), progress_sink_survives_poisoned_state(), progress_sink_with(), UNDO_LOCK, ProgressState, progress_lock(), ProgressPanel

### Community 48 - "Sidebar Drives Model"
Cohesion: 0.12
Nodes (23): config_dir(), custom_directory_labels_are_title_cased(), default_pins_path(), DriveInfo, drives(), expand_user_dir(), file_name_or_full(), HIDDEN_MOUNT_PREFIXES (+15 more)

### Community 49 - "Nav Controller"
Cohesion: 0.17
Nodes (7): NavController, NavEvent, LocationCancelled, LocationOpened, Navigated, SetViewMode, ToggleSearch

### Community 50 - "Theme Tests"
Cohesion: 0.13
Nodes (19): bundled_dark_tokens_use_matugen_roles(), bundled_light_tokens_use_matugen_roles(), dark_overrides_parse_from_toml(), default_token_path_is_under_stoa_config(), elevation_overrides_merge(), every_color_role_name_round_trips_through_toml(), expected(), hex_colors_round_trip_with_alpha() (+11 more)

### Community 52 - "Entry Listing & Selection"
Cohesion: 0.14
Nodes (5): select_all_and_clear_selection(), Selection, SelectionMark, Entry, dirs_first()

### Community 53 - "Breadcrumbs"
Cohesion: 0.16
Nodes (17): BreadcrumbPath, BreadcrumbSegment, collapses_repeated_separators_and_trailing_slash(), empty_path_becomes_current_directory(), every_segment_keeps_exact_bytes_for_navigation(), keeps_relative_and_parent_segments(), non_utf8_name_is_lossy_in_label_but_exact_in_path(), non_utf8_with_trailing_separators_stays_exact_in_paths() (+9 more)

### Community 54 - "Navigation History"
Cohesion: 0.15
Nodes (10): back_and_forward_on_empty_history_are_noops(), back_and_forward_walk_both_stacks(), go_records_previous_and_clears_forward(), History<T>, interleaved_back_forward_keep_stacks_balanced(), navigating_to_a_forward_entry_truncates_the_whole_forward_stack(), replace_and_clear_do_not_change_history_depth(), revisiting_current_does_not_add_history() (+2 more)

### Community 55 - "Undo Stack"
Cohesion: 0.17
Nodes (18): Operation, Copy, CreateFolder, Delete, Move, Rename, RestoreFromTrash, Trash (+10 more)

### Community 56 - "Desktop Entry Parsing"
Cohesion: 0.15
Nodes (16): entries_without_field_codes_still_receive_paths(), entry(), file_uri(), initial_launch(), launch_commands(), LaunchMode, Browse, Pick (+8 more)

### Community 57 - "Visual Monitor Plugin"
Cohesion: 0.14
Nodes (17): appArgs(), asText(), execFileAsync, formatResult(), inspectProcesses(), Mode, parsePidState(), PidState (+9 more)

### Community 58 - "Properties Formatting"
Cohesion: 0.15
Nodes (11): display_path(), format_modified(), format_size(), aggregate(), aggregate_summary(), display_entry_name(), Entry, EntryKind (+3 more)

### Community 59 - "Sort Keys & Ordering"
Cohesion: 0.11
Nodes (13): SortKey, Accessed, .ALL, Created, Kind, Modified, Name, Size (+5 more)

### Community 60 - "Fake Backend & Plans"
Cohesion: 0.22
Nodes (8): apply_operation(), entry(), FakeBackend, noop(), permanent_delete_returns_invalid_token(), same_file_plan_does_not_report_other_conflicts(), undo_is_lifo_and_tokens_cannot_be_replayed(), undo_trash_restores_every_path()

### Community 61 - "App Module Layout"
Cohesion: 0.11
Nodes (6): APP_ID, init_logging(), main(), forward_to_running(), open_listener(), runtime_socket_path()

### Community 62 - "Dialog Buttons & Space"
Cohesion: 0.31
Nodes (8): action_button(), choice(), danger(), filled(), surface(), text(), title(), tonal()

### Community 63 - "List Rendering & Layout"
Cohesion: 0.34
Nodes (5): circle(), icon(), bind!, node(), pill()

### Community 64 - "Keymap GPU Bindings"
Cohesion: 0.19
Nodes (10): KeymapError, DuplicateBinding, InvalidKey, OverlappingBinding, Parse, Read, UnknownAction, UnknownContext (+2 more)

### Community 65 - "Chrome Actions"
Cohesion: 0.11
Nodes (18): ChromeAction, .ALL, Copy, Cut, NewFolder, Open, Paste, Rename (+10 more)

### Community 66 - "Debounce Utility"
Cohesion: 0.19
Nodes (11): cancel_invalidates_pending_value(), cancel_then_schedule_reuses_slot_with_new_generation(), Debounce<T>, hold_value_until_deadline(), latest_value_wins_and_generation_advances(), non_monotonic_now_does_not_drop_or_double_fire(), poll_fires_only_once_per_schedule(), reschedule_after_fire_creates_a_fresh_callback() (+3 more)

### Community 68 - "Location Bar History"
Cohesion: 0.12
Nodes (9): History, LocationBar, NavSnapshot, NavSource, Breadcrumb, HistoryBack, HistoryForward, Location (+1 more)

### Community 69 - "Visual Monitor Script"
Cohesion: 0.24
Nodes (17): app_cmd, cleanup_on_failure(), die(), pid_matches(), print_warning(), proc_start(), read_state(), stoa-visual-monitor.sh script (+9 more)

### Community 70 - "Context Menu Keymap Bindings"
Cohesion: 0.21
Nodes (6): ContextMenuBindings, KeymapShortcutProvider, OpenWithProvider, with_context_menu(), with_keymap_context_menu(), files()

### Community 71 - "Listing Apply Pipeline"
Cohesion: 0.19
Nodes (5): EntryKey, Size, PreparedListing, PreparedRow, RowCache

### Community 72 - "Settings Sections"
Cohesion: 0.14
Nodes (12): element_id(), Item, Heading, Placeholder, Row, Tail, payload_paths(), Section (+4 more)

### Community 73 - "Theme State"
Cohesion: 0.17
Nodes (3): theme_element_id(), ThemeState, stable_element_ids_are_repeatable()

### Community 77 - "Sidebar Events"
Cohesion: 0.16
Nodes (12): activate_event(), SidebarEvent, Eject, GoBack, GoForward, GoToParent, Navigate, PinPaths (+4 more)

### Community 79 - "Filter Ordering"
Cohesion: 0.41
Nodes (13): duplicate_ids_are_ordered_deterministically_by_path_then_stably(), empty_inputs_and_empty_results_are_safe(), entry(), every_sort_key_handles_empty_and_duplicate_ids(), filter_and_order(), filtering_happens_before_ordering(), filtering_then_ordering_matches_ordering_then_filtering(), folders_come_first_and_name_sort_is_case_sensitive() (+5 more)

### Community 80 - "Architecture Rules & Mandates"
Cohesion: 0.18
Nodes (8): Default Compile Gate (cargo check -p stoa-app --bin stoa), Fixed Cargo Environment (target dir, dev profile, incremental), Monitor Runs Opt-In, Private, No Zombies, Stoa Agent Entrypoint, Emergency Build Halt / Serialized Gates, In-Repo Acceptance Binary Target, Nested KWin Monitor Smoke (opt-in), One Target Dir and One Flag Set

### Community 81 - "GPUI Practice Decisions"
Cohesion: 0.17
Nodes (5): Generation Guard for Background Listings, Vendored gpui-base Rc::ptr_eq Layout Fix, list_window Streaming First-Rows API, Stoa GPUI Performance and Runtime Practice, GPUI Reviewer Checklist

### Community 84 - "KDE Platform Events"
Cohesion: 0.29
Nodes (10): content(), font(), path(), reads_last_value_in_the_named_section(), value(), value_in(), install(), kde_icon_theme() (+2 more)

### Community 85 - "MIME Display Names"
Cohesion: 0.29
Nodes (8): display_name(), display_name_owned(), format_modified_compact(), kind_label(), mime_essence(), mime_info(), mime_is_subclass(), type_label()

### Community 86 - "Backend Filtering"
Cohesion: 0.20
Nodes (7): BackendFilter, FilterBackend, FilterEvent, Changed, Cleared, Started, Debounce

### Community 87 - "Keymap Service"
Cohesion: 0.27
Nodes (9): case_variants_keep_canonical_action_names(), duplicate_binding_is_an_error_not_a_panic(), empty_context_tables_keep_defaults(), keymap_file(), load_safely(), malformed_toml_is_an_error_not_a_panic(), missing_config_uses_defaults(), shortcut_label_safely() (+1 more)

### Community 89 - "List Columns & Events"
Cohesion: 0.20
Nodes (6): ListColumn, Accessed, Created, Kind, Modified, Name

### Community 91 - "Sidebar Rows"
Cohesion: 0.26
Nodes (8): SidebarRow, Drive, Pin, Place, SidebarRows, DisplayRow, row_key(), same_rows()

### Community 92 - "File Change Tracking"
Cohesion: 0.21
Nodes (11): ChangeKind, Created, Modified, Removed, Renamed, flush(), flush_drains_sorted_changes_into_the_sink(), rank() (+3 more)

### Community 93 - "Scope & Design Docs"
Cohesion: 0.24
Nodes (11): Stoa Monogram Logo (Transparent SVG), Stoa App Icon on Dark Rounded Square, Typed Errors at Boundaries, Agent Build Plan (Supervisor + 17 Subagents), text/uri-list Clipboard Interop, Core Engine Spec (Plan Then Execute), M0 Spike Milestone, Merge Gates (+3 more)

### Community 94 - "Path Encoding"
Cohesion: 0.25
Nodes (4): decode(), encode(), encoded_paths_stay_ascii(), paths_round_trip_exactly()

### Community 95 - "Icon Loading"
Cohesion: 0.20
Nodes (7): mime_icon_path(), has_icon(), icon_bytes(), palette(), process_svg(), stored_theme(), SystemIcons

### Community 96 - "Supervisor Verdicts & Gates"
Cohesion: 0.24
Nodes (8): Core Contract v2 (undo token, CancelHandle, ApplyOptions, RestoreFromTrash, Plan.steps), M0 Verdict: No-Go, C7 Release Performance Gate (stoa-perf/1), Q1 Workaround Ledger (8 workarounds), Stoa Supervisor Decision Record, LIFO-Only Undo with INVALID_UNDO_TOKEN = 0, No Commit Until Operator Visual Acceptance, Milestone Ladder M0-M6

### Community 97 - "Icon Theme Application"
Cohesion: 0.27
Nodes (6): apply_icon_theme(), hex_color(), icon_resource(), invalidate_icons(), palette_from(), sync_theme()

### Community 100 - "KDE Icon Cache"
Cohesion: 0.33
Nodes (6): CACHE, HAS_ICON, KDE_THEME, PALETTE, versioned_icon(), VERSIONED_PATHS

### Community 101 - "Operation Kinds"
Cohesion: 0.22
Nodes (8): OperationKind, Copy, CreateFolder, Delete, Move, Rename, RestoreFromTrash, Trash

### Community 103 - "Entry Listing & Selection"
Cohesion: 0.25
Nodes (3): non_utf8_names_display_lossily_and_key_exactly(), selection_survives_reorder(), EntryId

### Community 104 - "Clipboard & Wayland Decisions"
Cohesion: 0.33
Nodes (4): arboard Clipboard Spike (S3), Clipboard Ownership in Long-Lived App Process, Strict Wayland-Only Decision, Picker Mode (stoa --pick / --pick-dir)

### Community 105 - "Navigation State"
Cohesion: 0.33
Nodes (3): ViewMode, Grid, List

### Community 106 - "List Columns & Events"
Cohesion: 0.33
Nodes (5): FileListEvent, ListingFailed, OpenPath, SelectionChanged, SettingsChanged

### Community 107 - "Theme Watch Signals"
Cohesion: 0.47
Nodes (6): Snapshot, Content, snapshot(), Missing, snapshot_tracks_missing_and_changed_config(), Unreadable

### Community 110 - "Single Source of Truth Rules"
Cohesion: 0.60
Nodes (4): stoa-app/src/display.rs Shared Display Formatting, Grid View Mode (List/Grid Toggle), NavSnapshot Single Navigation Truth, SettingsStore Single Config Store

### Community 111 - "Display Mode Icons"
Cohesion: 0.40
Nodes (4): EffectiveDisplayMode, Icons, None, Thumbnails

### Community 112 - "Navigation Commands"
Cohesion: 0.60
Nodes (3): expand_home(), suggest(), Suggestion

### Community 113 - "M3 Motion Tokens"
Cohesion: 0.40
Nodes (5): EasingKind, Emphasized, Standard, StandardAccelerate, StandardDecelerate

### Community 114 - "Scope & Design Docs"
Cohesion: 0.50
Nodes (4): Dolphin-Style Linear Undo, Key Contexts, Modal Key Model, v0.1 In-Scope Feature Set

### Community 115 - "Watch Reload States"
Cohesion: 0.50
Nodes (4): Output, Error, Reload, Stale

### Community 116 - "Directory Watch"
Cohesion: 0.50
Nodes (4): Signal, Event, Stop, Timer

### Community 118 - "Workspace Crates"
Cohesion: 0.67
Nodes (3): stoa-app, stoa-bench, stoa-core

## Knowledge Gaps
- **213 isolated node(s):** `LocationText<'a>`, `Copy`, `Move`, `CreateDirectory`, `Transfer` (+208 more)
  These have ≤1 connection - possible missing edges or undocumented components. (Counts symbols only; 732 node(s) total have ≤1 connection when file, concept and rationale nodes are included.)
- **27 thin communities (<3 nodes) omitted from report** — run `graphify query` to explore isolated nodes.

## Suggested Questions
_Questions this graph is uniquely positioned to answer:_

- **Why does `Entry` connect `Entry Listing & Selection` to `File Operations Common`, `Workspace Drag Payloads`, `Benchmark Harness`, `Core Backend API`, `Conflict Operation Runner`, `Filter Bar View`, `Entry Listing & Selection`, `App Shell Services`, `Core Runtime Primitives`, `Status Bar View`, `Path Matching Utilities`, `Entry Listing & Selection`, `List Virtualization & Row Cache`, `File List Controller Actions`, `Local Backend`, `List Controller`, `Open With Launching`, `Workspace Settings Apply`, `Sort Keys & Ordering`, `Fake Backend & Plans`, `Listing Apply Pipeline`, `Filter Controller`, `Filter Ordering`, `MIME Display Names`, `Backend Filtering`, `Entry Listing & Selection`?**
  _High betweenness centrality (0.059) - this node is a cross-community bridge._
- **What connects `LocationText<'a>`, `Copy`, `Move` to the rest of the system?**
  _213 weakly-connected nodes found - possible documentation gaps or missing edges._
- **Should `File Operations Common` be split into smaller, more focused modules?**
  _Cohesion score 0.0597778169634985 - nodes in this community are weakly interconnected._
- **Why does `FileList` connect `File List Controller Actions` to `Settings Store & Popup`, `Workspace Drag Payloads`, `List Cell Rendering`, `Core Backend API`, `Listing Apply Pipeline`, `Thumbnail Cache`, `List Columns & Events`, `List Display & Icons`, `File List Orchestration`, `Drag Band Selection`, `Entry Listing & Selection`, `App Shell Services`, `Core Runtime Primitives`, `Display Options & Grid`, `List Columns & Events`, `List Virtualization & Row Cache`?**
  _High betweenness centrality (0.040) - this node is a cross-community bridge._
- **Should `Dialog State & Rename Tests` be split into smaller, more focused modules?**
  _Cohesion score 0.051096491228070175 - nodes in this community are weakly interconnected._
- **Why does `Workspace` connect `App Shell Services` to `Settings Form Controls`, `Settings Store & Popup`, `Workspace Drag Payloads`, `Workspace Sync`, `Sidebar View State`, `Core Backend API`, `Benchmark Profiling`, `Properties Popup`, `Workspace Settings Apply`, `App Dialog Views`, `Progress Panel & Sinks`, `Filter Bar View`, `Undo Stack`, `App Module Layout`, `File List Controller Actions`?**
  _High betweenness centrality (0.037) - this node is a cross-community bridge._
- **Should `Settings Store & Popup` be split into smaller, more focused modules?**
  _Cohesion score 0.05518207282913165 - nodes in this community are weakly interconnected._