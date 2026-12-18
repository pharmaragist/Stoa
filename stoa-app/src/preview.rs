//! Preview sidebar.
//!
//! The panel only renders listing metadata and asynchronously loaded preview
//! data. Nothing here stats, decodes or reads a file on the foreground: the
//! thumbnail cache and a bounded background read do the work, and a generation
//! guard drops results for a selection that has already moved on. Every display
//! string is formatted once when the selection changes, never in `render`.

use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, ImageSource, InteractiveElement as _,
    IntoElement, ObjectFit, ParentElement as _, Render, SharedString, Styled as _,
    StyledImage as _, Window, div, img, px,
};
use gpui_component::ActiveTheme as _;
use gpui_component::IconName;
use gpui_component::Sizable as _;
use gpui_component::Size;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::description_list::{DescriptionItem, DescriptionList};
use gpui_component::empty::{Empty, EmptyDescription, EmptyHeader, EmptyTitle};
use gpui_component::scroll::ScrollableElement as _;
use stoa_core::api::{Entry, EntryKind};

use crate::display::{display_name_owned, display_path, format_modified, format_size, kind_label, mime_essence};
use crate::settings::PreviewMode;
use crate::system_icons::{FILE_ICON, FILE_SYMLINK_ICON, FOLDER_ICON, icon_resource};
use crate::thumbnail::{ThumbnailCache, ThumbnailInfo, ThumbnailKey, supports_mime};

const TEXT_PREVIEW_LIMIT: u64 = 4096;

/// Display strings derived from the selected entry once per selection change.
struct Details {
    name: SharedString,
    kind: SharedString,
    mime: SharedString,
    size: Option<SharedString>,
    modified: SharedString,
    path: SharedString,
    link_target: Option<SharedString>,
}

impl Details {
    fn new(entry: &Entry) -> Self {
        let kind = entry.visual_kind();
        Self {
            name: SharedString::from(display_name_owned(&entry.name)),
            kind: SharedString::from(kind_label(kind)),
            mime: SharedString::from(mime_essence(&entry.path)),
            size: (kind != EntryKind::Directory)
                .then(|| SharedString::from(format_size(entry.size))),
            modified: SharedString::from(format_modified(entry.modified)),
            path: SharedString::from(display_path(&entry.path)),
            link_target: entry
                .link_target
                .map(|target| SharedString::from(kind_label(target))),
        }
    }
}

pub struct PreviewView {
    mode: PreviewMode,
    width_steps: f32,
    open: bool,
    entry: Option<Entry>,
    details: Option<Details>,
    thumb_key: Option<ThumbnailKey>,
    text: Option<SharedString>,
    generation: u64,
    thumbnails: Entity<ThumbnailCache>,
}

impl PreviewView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let thumbnails = cx.new(|_| ThumbnailCache::new());
        cx.subscribe(&thumbnails, |_, _, _, cx| cx.notify()).detach();
        Self {
            mode: PreviewMode::OnDemand,
            width_steps: crate::settings::SettingsSnapshot::default().preview_width,
            open: false,
            entry: None,
            details: None,
            thumb_key: None,
            text: None,
            generation: 0,
            thumbnails,
        }
    }

    pub fn width_steps(&self) -> f32 {
        self.width_steps
    }

    pub fn visible(&self) -> bool {
        match self.mode {
            PreviewMode::Disabled => false,
            PreviewMode::OnDemand => self.open,
            PreviewMode::Always => true,
        }
    }

    /// Applies settings pushed from the store or settings dialog.
    pub fn apply_settings(
        &mut self,
        mode: PreviewMode,
        width_steps: f32,
        cx: &mut Context<Self>,
    ) {
        let changed = self.mode != mode || (self.width_steps - width_steps).abs() >= f32::EPSILON;
        if !changed {
            return;
        }
        match mode {
            PreviewMode::Disabled => self.open = false,
            PreviewMode::Always => self.open = true,
            PreviewMode::OnDemand => {}
        }
        self.mode = mode;
        self.width_steps = width_steps;
        cx.notify();
    }

    /// On-demand toggle (Space). Does nothing in the fixed modes.
    pub fn toggle(&mut self, cx: &mut Context<Self>) -> Option<&'static str> {
        match self.mode {
            PreviewMode::OnDemand => {
                self.open = !self.open;
                cx.notify();
                None
            }
            PreviewMode::Disabled => Some("Preview is disabled in settings"),
            PreviewMode::Always => Some("Preview is always shown"),
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.mode == PreviewMode::OnDemand && self.open {
            self.open = false;
            cx.notify();
        }
    }

    pub fn set_selection(&mut self, selected: &[Entry], cx: &mut Context<Self>) {
        let single = match selected {
            [entry] => Some(entry.clone()),
            _ => None,
        };
        if single == self.entry {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        self.entry = single;
        self.thumb_key = None;
        self.text = None;
        let Some(entry) = self.entry.clone() else {
            self.details = None;
            cx.notify();
            return;
        };
        let details = Details::new(&entry);
        let mime = details.mime.clone();
        self.details = Some(details);
        self.request_preview(&entry, mime, cx);
        cx.notify();
    }

    fn request_preview(&mut self, entry: &Entry, mime: SharedString, cx: &mut Context<Self>) {
        if supports_mime(&mime) {
            let key = ThumbnailKey::new(&entry.path);
            let info = ThumbnailInfo {
                key: key.clone(),
                source: Arc::from(entry.path.as_path()),
                mime: mime.clone(),
            };
            self.thumbnails.update(cx, |cache, cx| {
                cache.request(&info.key, &info.source, entry.modified, &info.mime, cx);
            });
            self.thumb_key = Some(key);
            return;
        }
        if entry.is_dir() || !is_text_mime(&mime, &entry.path) {
            return;
        }
        let path = entry.path.clone();
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let text = cx
                .background_executor()
                .spawn(async move { read_text_preview(&path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.text = text;
                cx.notify();
            });
        })
        .detach();
    }

    fn icon(entry: &Entry) -> AnyElement {
        let icon = match entry.visual_kind() {
            EntryKind::Directory => FOLDER_ICON,
            EntryKind::Symlink => FILE_SYMLINK_ICON,
            _ => FILE_ICON,
        };
        img(ImageSource::Resource(icon_resource(icon)))
            .w(px(44.))
            .h(px(44.))
            .into_any_element()
    }
}

fn is_text_mime(mime: &str, path: &Path) -> bool {
    if mime.starts_with("text/") {
        return true;
    }
    let supported = [
        "application/json",
        "application/xml",
        "application/toml",
        "application/x-shellscript",
        "application/x-yaml",
        "application/javascript",
        "application/x-desktop",
    ];
    if supported.contains(&mime) {
        return true;
    }
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some(
            "rs" | "toml" | "md" | "txt" | "json" | "yaml" | "yml" | "sh" | "py" | "js" | "ts"
                | "css" | "html" | "ini" | "conf" | "log" | "desktop"
        )
    )
}

/// Reads at most [`TEXT_PREVIEW_LIMIT`] bytes off the foreground. Invalid UTF-8
/// is replaced instead of rejecting the whole preview.
fn read_text_preview(path: &Path) -> Option<SharedString> {
    let file = std::fs::File::open(path).ok()?;
    let mut buffer = Vec::new();
    file.take(TEXT_PREVIEW_LIMIT).read_to_end(&mut buffer).ok()?;
    if buffer.is_empty() {
        return Some(SharedString::default());
    }
    Some(SharedString::from(
        String::from_utf8_lossy(&buffer).into_owned(),
    ))
}

impl Render for PreviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.theme().semantic_tokens();
        let metadata_max_height = (window.viewport_size().height * 0.4).max(px(140.));
        let spacing = &tokens.spacing;
        let Some(entry) = self.entry.as_ref() else {
            return div()
                .size_full()
                .min_w_0()
                .flex()
                .flex_col()
                .p(spacing.md)
                .border_l(tokens.spacing.hairline)
                .border_color(tokens.colors.border)
                .bg(tokens.colors.background)
                .child(
                    Empty::new().header(
                        EmptyHeader::new()
                            .title(EmptyTitle::new().child("Nothing selected"))
                            .description(
                                EmptyDescription::new()
                                    .child("Select a file to see its preview."),
                            ),
                    ),
                )
                .into_any_element();
        };

        let thumbnail = self
            .thumb_key
            .as_ref()
            .and_then(|key| self.thumbnails.read(cx).resource(key));
        let body: AnyElement = if let Some(source) = thumbnail {
            div()
                .size_full()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .rounded(tokens.radius.md)
                .bg(tokens.colors.muted)
                .child(
                    img(ImageSource::Resource(source))
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element()
        } else if let Some(text) = self.text.clone() {
            div()
                .id("preview-text")
                .size_full()
                .min_h_0()
                .overflow_y_scrollbar()
                .rounded(tokens.radius.md)
                .bg(tokens.colors.muted)
                .p(spacing.sm)
                .text_size(tokens.typography.xs.size)
                .text_color(tokens.colors.foreground)
                .whitespace_normal()
                .child(text)
                .into_any_element()
        } else {
            div()
                .size_full()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(spacing.sm)
                .rounded(tokens.radius.md)
                .bg(tokens.colors.muted)
                .child(Self::icon(entry))
                .child(
                    div()
                        .text_size(tokens.typography.xs.size)
                        .text_color(tokens.colors.muted_foreground)
                        .child("No preview available"),
                )
                .into_any_element()
        };

        let mut items = Vec::with_capacity(7);
        if let Some(details) = self.details.as_ref() {
            items.push(DescriptionItem::new("Kind").value(details.kind.clone()));
            items.push(DescriptionItem::new("MIME").value(details.mime.clone()));
            if let Some(size) = details.size.as_ref() {
                items.push(DescriptionItem::new("Size").value(size.clone()));
            }
            items.push(DescriptionItem::new("Modified").value(details.modified.clone()));
            if let Some(target) = details.link_target.as_ref() {
                items.push(DescriptionItem::new("Link target").value(target.clone()));
            }
            items.push(
                DescriptionItem::new("Path").value(
                    div()
                        .min_w_0()
                        .whitespace_normal()
                        .child(details.path.clone())
                        .into_any_element(),
                ),
            );
        }

        let close = Button::new("preview-close")
            .icon(IconName::Close)
            .ghost()
            .with_size(Size::Small)
            .tooltip("Close preview")
            .on_click(cx.listener(|this, _, _, cx| this.close(cx)));

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(spacing.sm)
            .min_w_0()
            .px(spacing.md)
            .pt(spacing.md)
            .pb(spacing.sm)
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(tokens.typography.md.size)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(
                        self.details
                            .as_ref()
                            .map(|details| details.name.clone())
                            .unwrap_or_default(),
                    ),
            )
            .when(self.mode == PreviewMode::OnDemand, |header| {
                header.child(close)
            });

        div()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .border_l(tokens.spacing.hairline)
            .border_color(tokens.colors.border)
            .bg(tokens.colors.background)
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px(spacing.md)
                    .py(spacing.sm)
                    .child(body),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .min_h_0()
                    .min_w_0()
                    .max_h(metadata_max_height)
                    .overflow_y_scrollbar()
                    .px(spacing.md)
                    .pb(spacing.md)
                    .pt(spacing.xs)
                    .border_t(tokens.spacing.hairline)
                    .border_color(tokens.colors.border)
                    .child(
                        DescriptionList::horizontal()
                            .columns(1)
                            .bordered(false)
                            .label_width(px(72.))
                            .with_size(Size::Small)
                            .children(items),
                    ),
            )
            .into_any_element()
    }
}
