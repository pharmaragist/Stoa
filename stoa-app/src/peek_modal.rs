//! Quick Look / Peek Modal (`Ctrl+Space`) with bloom animation, video/audio
//! playback controls, fast cached PDF viewer, and image controls.

use std::cell::Cell;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Bounds, Context, FocusHandle, Focusable, FontWeight, ImageSource,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ObjectFit,
    ParentElement as _, Pixels, Render, RenderImage, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, canvas, div, img, px,
    relative,
};
use gpui_component::ActiveTheme as _;
use gpui_component::Icon;
use gpui_kit_assets::IconName as AssetIcon;

use crate::display::mime_essence;
use crate::media_player::{MediaPlayer, PlayerSnapshot, format_timestamp};
use crate::preview_tools::{ImageToolOp, apply_image_op, pdf_page_count, render_pdf_page_dpi};

const PEEK_TEXT_LIMIT: usize = 32 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PeekKind {
    Image,
    Video,
    Audio,
    Pdf,
    Text,
    Unsupported,
}

pub struct PeekModal {
    path: PathBuf,
    title: SharedString,
    kind: PeekKind,
    // Image state
    image_frame: Option<Arc<RenderImage>>,
    image_zoomed: bool,
    image_busy: bool,
    image_status: Option<SharedString>,
    // PDF state (cached + prefetch next page)
    pdf_page: usize,
    pdf_total: Option<usize>,
    pdf_cache: HashMap<usize, Arc<RenderImage>>,
    pdf_loading: bool,
    // Media state
    media_player: Option<MediaPlayer>,
    media_frame: Option<Arc<RenderImage>>,
    media_snapshot: PlayerSnapshot,
    media_pos_label: SharedString,
    media_dur_label: SharedString,
    media_error: Option<SharedString>,
    seek_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    // Text state
    text_content: Option<SharedString>,
    // Lifecycle
    revealed: bool,
    generation: u64,
    on_close: Rc<dyn Fn(&mut App)>,
    on_modified: Rc<dyn Fn(&mut App)>,
    focus_handle: FocusHandle,
}

impl Focusable for PeekModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl PeekModal {
    pub fn new(
        path: PathBuf,
        cx: &mut Context<Self>,
        on_modified: impl Fn(&mut App) + 'static,
        on_close: impl Fn(&mut App) + 'static,
    ) -> Self {
        let title = path
            .file_name()
            .map(|n| SharedString::from(n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| SharedString::new_static("Preview"));
        let mime = mime_essence(&path);
        let kind = if mime.starts_with("image/") {
            PeekKind::Image
        } else if mime.starts_with("video/") {
            PeekKind::Video
        } else if mime.starts_with("audio/") {
            PeekKind::Audio
        } else if mime == "application/pdf" {
            PeekKind::Pdf
        } else if mime.starts_with("text/")
            || matches!(
                path.extension().and_then(|e| e.to_str()).unwrap_or(""),
                "rs" | "toml" | "json" | "md" | "yaml" | "yml" | "sh" | "py" | "js" | "ts" | "c"
                    | "h" | "cpp" | "css" | "html" | "xml" | "ini" | "conf" | "log"
            )
        {
            PeekKind::Text
        } else {
            PeekKind::Unsupported
        };

        let mut modal = Self {
            path,
            title,
            kind,
            image_frame: None,
            image_zoomed: false,
            image_busy: false,
            image_status: None,
            pdf_page: 1,
            pdf_total: None,
            pdf_cache: HashMap::new(),
            pdf_loading: false,
            media_player: None,
            media_frame: None,
            media_snapshot: PlayerSnapshot::default(),
            media_pos_label: SharedString::new_static("0:00"),
            media_dur_label: SharedString::new_static("0:00"),
            media_error: None,
            seek_bounds: Rc::new(Cell::new(None)),
            text_content: None,
            revealed: false,
            generation: 1,
            on_close: Rc::new(on_close),
            on_modified: Rc::new(on_modified),
            focus_handle: cx.focus_handle(),
        };
        modal.start_load(cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            let _ = this.update(cx, |m, cx| {
                m.revealed = true;
                cx.notify();
            });
        })
        .detach();
        modal
    }

    pub fn focus_modal(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
    }

    fn start_load(&mut self, cx: &mut Context<Self>) {
        let path = self.path.clone();
        let generation = self.generation;
        match self.kind {
            PeekKind::Image => {
                cx.spawn(async move |this, cx| {
                    let frame = cx
                        .background_executor()
                        .spawn(async move { load_image_frame(&path) })
                        .await;
                    let _ = this.update(cx, |modal, cx| {
                        if modal.generation != generation {
                            return;
                        }
                        modal.image_frame = frame;
                        cx.notify();
                    });
                })
                .detach();
            }
            PeekKind::Pdf => {
                self.pdf_loading = true;
                cx.spawn(async move |this, cx| {
                    let path_clone = path.clone();
                    let (total, page1) = cx
                        .background_executor()
                        .spawn(async move {
                            let total = pdf_page_count(&path_clone);
                            let p1 = render_pdf_page_dpi(&path_clone, 1, 96).ok();
                            (total, p1)
                        })
                        .await;
                    let _ = this.update(cx, |modal, cx| {
                        if modal.generation != generation {
                            return;
                        }
                        modal.pdf_total = total;
                        if let Some(frame) = page1 {
                            modal.pdf_cache.insert(1, frame);
                        }
                        modal.pdf_loading = false;
                        cx.notify();
                        if total.unwrap_or(0) >= 2 {
                            modal.prefetch_pdf_page(2, cx);
                        }
                    });
                })
                .detach();
            }
            PeekKind::Video | PeekKind::Audio => {
                let is_video = self.kind == PeekKind::Video;
                match MediaPlayer::start(path, is_video, false) {
                    Ok(player) => {
                        self.media_player = Some(player);
                        self.start_media_poll(cx);
                    }
                    Err(err) => {
                        self.media_error = Some(SharedString::from(err));
                    }
                }
            }
            PeekKind::Text => {
                cx.spawn(async move |this, cx| {
                    let text = cx
                        .background_executor()
                        .spawn(async move { read_peek_text(&path) })
                        .await;
                    let _ = this.update(cx, |modal, cx| {
                        if modal.generation != generation {
                            return;
                        }
                        modal.text_content = text;
                        cx.notify();
                    });
                })
                .detach();
            }
            PeekKind::Unsupported => {}
        }
    }

    fn start_media_poll(&mut self, cx: &mut Context<Self>) {
        let generation = self.generation;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(33))
                .await;
            let keep_going = this
                .update(cx, |modal, cx| {
                    if modal.generation != generation {
                        return false;
                    }
                    let Some(player) = modal.media_player.as_ref() else {
                        return false;
                    };
                    let (snap, frame_bytes) = player.poll();
                    modal.media_pos_label =
                        SharedString::from(format_timestamp(snap.position));
                    modal.media_dur_label =
                        SharedString::from(format_timestamp(snap.duration));
                    modal.media_snapshot = snap;
                    if let Some((w, h, bytes)) = frame_bytes {
                        if let Some(rgba) = image::RgbaImage::from_raw(w, h, bytes) {
                            modal.media_frame =
                                Some(Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])));
                        }
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !keep_going {
                break;
            }
        })
        .detach();
    }

    fn prefetch_pdf_page(&mut self, page: usize, cx: &mut Context<Self>) {
        if self.pdf_cache.contains_key(&page) {
            return;
        }
        if let Some(total) = self.pdf_total {
            if page == 0 || page > total {
                return;
            }
        }
        let path = self.path.clone();
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let frame = cx
                .background_executor()
                .spawn(async move { render_pdf_page_dpi(&path, page, 96).ok() })
                .await;
            let _ = this.update(cx, |modal, cx| {
                if modal.generation != generation {
                    return;
                }
                if let Some(frame) = frame {
                    modal.pdf_cache.insert(page, frame);
                    if modal.pdf_page == page {
                        modal.pdf_loading = false;
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn step_pdf(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(total) = self.pdf_total else {
            return;
        };
        let next = (self.pdf_page as isize + delta).clamp(1, total as isize) as usize;
        if next == self.pdf_page {
            return;
        }
        self.pdf_page = next;
        if self.pdf_cache.contains_key(&next) {
            self.pdf_loading = false;
            cx.notify();
            self.prefetch_pdf_page(next + 1, cx);
            return;
        }
        self.pdf_loading = true;
        cx.notify();
        self.prefetch_pdf_page(next, cx);
        self.prefetch_pdf_page(next + 1, cx);
    }

    fn run_image_op(&mut self, op: ImageToolOp, cx: &mut Context<Self>) {
        if self.image_busy {
            return;
        }
        let path = self.path.clone();
        let generation = self.generation;
        let on_modified = self.on_modified.clone();
        self.image_busy = true;
        self.image_status = Some(SharedString::new_static("Applying…"));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    apply_image_op(&path, op)?;
                    Ok::<Option<Arc<RenderImage>>, String>(load_image_frame(&path))
                })
                .await;
            let _ = this.update(cx, |modal, cx| {
                if modal.generation != generation {
                    return;
                }
                modal.image_busy = false;
                match result {
                    Ok(frame) => {
                        modal.image_frame = frame;
                        modal.image_status = Some(SharedString::new_static(op.label()));
                    }
                    Err(err) => {
                        modal.image_status = Some(SharedString::from(err));
                    }
                }
                cx.notify();
            });
            let _ = cx.update(|cx| on_modified(cx));
        })
        .detach();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.media_player = None;
        let on_close = self.on_close.clone();
        on_close(cx);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => {
                self.close(cx);
                cx.stop_propagation();
            }
            "space" if event.keystroke.modifiers.control => {
                self.close(cx);
                cx.stop_propagation();
            }
            "space" => {
                if let Some(player) = self.media_player.as_ref() {
                    player.toggle_pause();
                    cx.stop_propagation();
                }
            }
            "left" => {
                if self.kind == PeekKind::Pdf {
                    self.step_pdf(-1, cx);
                    cx.stop_propagation();
                } else if let Some(player) = self.media_player.as_ref() {
                    let target = (self.media_snapshot.position - 5.0).max(0.0);
                    player.seek_absolute(target);
                    cx.stop_propagation();
                }
            }
            "right" => {
                if self.kind == PeekKind::Pdf {
                    self.step_pdf(1, cx);
                    cx.stop_propagation();
                } else if let Some(player) = self.media_player.as_ref() {
                    let dur = self.media_snapshot.duration.max(0.0);
                    let target = (self.media_snapshot.position + 5.0).min(dur);
                    player.seek_absolute(target);
                    cx.stop_propagation();
                }
            }
            _ => {}
        }
    }
}

impl Render for PeekModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let roles = crate::theme::color_roles(cx);
        let tokens = crate::theme::semantic_tokens(cx);
        let spring_policy = gpui_base::Spring::new(Duration::from_millis(160));
        let reduced = cx.theme().motion_tokens().duration_normal.is_zero();

        // Snappy reveal bloom animation: starts inset + transparent on frame 1,
        // then springs smoothly to full size + opaque.
        let target_pad = if self.revealed { 0.0_f32 } else { 40.0_f32 };
        let target_op = if self.revealed { 1.0_f32 } else { 0.0_f32 };
        let (bloom_pad, opacity) = if reduced {
            (0.0_f32, 1.0_f32)
        } else {
            let pad = gpui_base::spring(
                "peek-modal-bloom-pad",
                target_pad,
                spring_policy,
                window,
                cx,
            )
            .clamp(0.0, 48.0);
            let op = gpui_base::spring(
                "peek-modal-bloom-op",
                target_op,
                spring_policy,
                window,
                cx,
            )
            .clamp(0.0, 1.0);
            (pad, op)
        };

        let subtext = roles.on_surface_variant();
        let weak = cx.entity().downgrade();
        let weak_backdrop = weak.clone();

        let body = match self.kind {
            PeekKind::Image => {
                let visual = if let Some(frame) = self.image_frame.clone() {
                    let fit = if self.image_zoomed {
                        ObjectFit::None
                    } else {
                        ObjectFit::Cover
                    };
                    img(ImageSource::Render(frame))
                        .size_full()
                        .rounded(px(24.))
                        .object_fit(fit)
                        .into_any_element()
                } else {
                    div()
                        .text_size(tokens.typography.sm.size)
                        .text_color(subtext)
                        .child("Loading…")
                        .into_any_element()
                };
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .child(visual)
                    .into_any_element()
            }
            PeekKind::Pdf => {
                let visual = if let Some(frame) = self.pdf_cache.get(&self.pdf_page).cloned() {
                    img(ImageSource::Render(frame))
                        .size_full()
                        .rounded(px(24.))
                        .object_fit(ObjectFit::Contain)
                        .into_any_element()
                } else {
                    div()
                        .text_size(tokens.typography.sm.size)
                        .text_color(roles.on_surface_variant())
                        .child(if self.pdf_loading {
                            "Rendering page…"
                        } else {
                            "PDF preview unavailable"
                        })
                        .into_any_element()
                };
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .child(visual)
                    .into_any_element()
            }
            PeekKind::Video | PeekKind::Audio => {
                let visual = if let Some(err) = self.media_error.clone() {
                    div()
                        .text_size(tokens.typography.sm.size)
                        .text_color(roles.error())
                        .child(err)
                        .into_any_element()
                } else if let Some(frame) = self.media_frame.clone() {
                    img(ImageSource::Render(frame))
                        .size_full()
                        .rounded(px(24.))
                        .object_fit(ObjectFit::Cover)
                        .into_any_element()
                } else {
                    Icon::new(if self.kind == PeekKind::Video {
                        AssetIcon::Film
                    } else {
                        AssetIcon::Music
                    })
                    .size(px(48.))
                    .text_color(roles.on_surface_variant())
                    .into_any_element()
                };
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .child(visual)
                    .into_any_element()
            }
            PeekKind::Text => div()
                .id("peek-text-scroll")
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .p(tokens.spacing.lg)
                .text_size(tokens.typography.mono_md.size)
                .text_color(roles.on_surface())
                .child(
                    self.text_content
                        .clone()
                        .unwrap_or_else(|| SharedString::new_static("Loading…")),
                )
                .into_any_element(),
            PeekKind::Unsupported => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(tokens.typography.sm.size)
                .text_color(roles.on_surface_variant())
                .child("No quick preview available for this file type")
                .into_any_element(),
        };

        let controls = match self.kind {
            PeekKind::Image => {
                let busy = self.image_busy;
                let zoomed = self.image_zoomed;
                let ops = [
                    ("peek-ccw", AssetIcon::RotateCcw, ImageToolOp::RotateCcw),
                    ("peek-cw", AssetIcon::RotateCw, ImageToolOp::RotateCw),
                    ("peek-fh", AssetIcon::ArrowLeftRight, ImageToolOp::FlipH),
                    ("peek-fv", AssetIcon::ArrowUpDown, ImageToolOp::FlipV),
                ];
                let weak_zoom = weak.clone();
                Some(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(16.))
                        .children(ops.into_iter().map(|(id, icon, op)| {
                            let weak = weak.clone();
                            peek_icon_btn(id, Icon::new(icon), subtext, busy, move |_, _, cx| {
                                let _ = weak.update(cx, |m, cx| m.run_image_op(op, cx));
                            })
                        }))
                        .child(peek_icon_btn(
                            "peek-zoom",
                            Icon::new(if zoomed {
                                AssetIcon::Minimize2
                            } else {
                                AssetIcon::Maximize2
                            }),
                            subtext,
                            false,
                            move |_, _, cx| {
                                let _ = weak_zoom.update(cx, |m, cx| {
                                    m.image_zoomed = !m.image_zoomed;
                                    cx.notify();
                                });
                            },
                        ))
                        .into_any_element(),
                )
            }
            PeekKind::Pdf => {
                let page = self.pdf_page;
                let total = self.pdf_total.unwrap_or(1);
                let weak_prev = weak.clone();
                let weak_next = weak.clone();
                Some(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(24.))
                        .child(peek_icon_btn(
                            "peek-pdf-prev",
                            Icon::new(gpui_component::IconName::ChevronLeft),
                            subtext,
                            page <= 1,
                            move |_, _, cx| {
                                let _ = weak_prev.update(cx, |m, cx| m.step_pdf(-1, cx));
                            },
                        ))
                        .child(
                            div()
                                .text_size(tokens.typography.lg.size)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(subtext)
                                .child(SharedString::from(format!("{page} / {total}"))),
                        )
                        .child(peek_icon_btn(
                            "peek-pdf-next",
                            Icon::new(gpui_component::IconName::ChevronRight),
                            subtext,
                            page >= total,
                            move |_, _, cx| {
                                let _ = weak_next.update(cx, |m, cx| m.step_pdf(1, cx));
                            },
                        ))
                        .into_any_element(),
                )
            }
            PeekKind::Video | PeekKind::Audio => {
                let snap = &self.media_snapshot;
                let progress = if snap.duration > 0.0 {
                    (snap.position / snap.duration).clamp(0.0, 1.0) as f32
                } else {
                    0.0
                };
                let weak_play = weak.clone();
                let weak_mute = weak.clone();
                let weak_seek = weak.clone();
                let seek_bounds_measure = self.seek_bounds.clone();
                let seek_bounds_click = self.seek_bounds.clone();
                Some(
                    div()
                        .w(px(560.))
                        .max_w_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(16.))
                        .child(peek_icon_btn(
                            "peek-media-play",
                            Icon::new(if !snap.playing {
                                AssetIcon::Play
                            } else {
                                AssetIcon::Pause
                            }),
                            subtext,
                            false,
                            move |_, _, cx| {
                                let _ = weak_play.update(cx, |m, _| {
                                    if let Some(p) = m.media_player.as_ref() {
                                        p.toggle_pause();
                                    }
                                });
                            },
                        ))
                        .child(
                            div()
                                .text_size(tokens.typography.sm.size)
                                .text_color(subtext)
                                .child(self.media_pos_label.clone()),
                        )
                        .child(
                            div()
                                .id("peek-seek-bar")
                                .flex_1()
                                .h(px(28.))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
                                    let Some(bounds) = seek_bounds_click.get() else {
                                        return;
                                    };
                                    let w: f32 = bounds.size.width.into();
                                    if w <= 0.0 {
                                        return;
                                    }
                                    let x: f32 = (ev.position.x - bounds.origin.x).into();
                                    let frac = (x / w).clamp(0.0, 1.0) as f64;
                                    let _ = weak_seek.update(cx, |m, _| {
                                        if let Some(p) = m.media_player.as_ref() {
                                            let dur = m.media_snapshot.duration;
                                            if dur > 0.0 {
                                                p.seek_absolute(dur * frac);
                                            }
                                        }
                                    });
                                })
                                .child(
                                    div()
                                        .relative()
                                        .w_full()
                                        .h(px(5.))
                                        .rounded_full()
                                        .bg(gpui::white().alpha(0.25))
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .h_full()
                                                .w(relative(progress))
                                                .rounded_full()
                                                .bg(gpui::white()),
                                        )
                                        .child(
                                            canvas(
                                                move |bounds, _, _| {
                                                    seek_bounds_measure.set(Some(bounds));
                                                },
                                                |_, _, _, _| {},
                                            )
                                            .absolute()
                                            .inset_0(),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .text_size(tokens.typography.sm.size)
                                .text_color(subtext)
                                .child(self.media_dur_label.clone()),
                        )
                        .child(peek_icon_btn(
                            "peek-media-mute",
                            Icon::new(if snap.muted {
                                AssetIcon::VolumeX
                            } else {
                                AssetIcon::Volume2
                            }),
                            subtext,
                            false,
                            move |_, _, cx| {
                                let _ = weak_mute.update(cx, |m, _| {
                                    if let Some(p) = m.media_player.as_ref() {
                                        p.toggle_mute();
                                    }
                                });
                            },
                        ))
                        .into_any_element(),
                )
            }
            _ => None,
        };

        let top_fade = gpui::linear_gradient(
            180.0,
            gpui::linear_color_stop(gpui::black().alpha(0.72), 0.0),
            gpui::linear_color_stop(gpui::transparent_black(), 1.0),
        );
        let bottom_fade = gpui::linear_gradient(
            0.0,
            gpui::linear_color_stop(gpui::black().alpha(0.76), 0.0),
            gpui::linear_color_stop(gpui::transparent_black(), 1.0),
        );

        div()
            .id("peek-modal-backdrop")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_scroll(|_, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                let _ = weak_backdrop.update(cx, |m, cx| m.close(cx));
            })
            .absolute()
            .inset_0()
            .bg(gpui::black().alpha(0.55 * opacity))
            .flex()
            .items_center()
            .justify_center()
            .p(px(20. + bloom_pad))
            .child(
                div()
                    .id("peek-modal-surface")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .relative()
                    .w(relative(0.92))
                    .h(relative(0.92))
                    .opacity(opacity)
                    .rounded(px(24.))
                    .bg(roles.surface_container())
                    .shadow_2xl()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    // Full-bleed item content
                    .child(body)
                    // Top fade shadow with large subtext title (no close button)
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .px(tokens.spacing.xl)
                            .pt(tokens.spacing.lg)
                            .pb(px(36.))
                            .bg(top_fade)
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_size(tokens.typography.xl.size)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(subtext)
                                    .child(self.title.clone()),
                            ),
                    )
                    // Bottom fade shadow with centered symbolic controls
                    .when_some(controls, |modal, bar| {
                        modal.child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .right_0()
                                .px(tokens.spacing.xl)
                                .pt(px(36.))
                                .pb(tokens.spacing.lg)
                                .bg(bottom_fade)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(bar),
                        )
                    }),
            )
    }
}

fn peek_icon_btn(
    id: &'static str,
    icon: Icon,
    color: gpui::Hsla,
    disabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .size(px(44.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .when(!disabled, |el| {
            el.cursor_pointer()
                .hover(|s| s.bg(gpui::white().alpha(0.14)))
                .on_click(on_click)
        })
        .when(disabled, |el| el.opacity(0.35))
        .child(icon.size(px(22.)).text_color(color))
}

fn load_image_frame(path: &PathBuf) -> Option<Arc<RenderImage>> {
    let mut rgba = image::open(path).ok()?.into_rgba8();
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])))
}

fn read_peek_text(path: &PathBuf) -> Option<SharedString> {
    let mut file = File::open(path).ok()?;
    let mut buf = vec![0u8; PEEK_TEXT_LIMIT];
    let n = file.read(&mut buf).ok()?;
    buf.truncate(n);
    Some(SharedString::from(String::from_utf8_lossy(&buf).into_owned()))
}
