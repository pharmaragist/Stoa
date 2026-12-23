use gpui::{Pixels, SharedString};
use gpui_component::SemanticThemeTokens;
use serde::{Deserialize, Serialize};
use stoa_core::api::EntryKind;

use crate::settings::LIST_ICON_VISIBILITY_MIN_SCALE;
use crate::system_icons;

/// User-selected layout for the file list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ViewMode {
    #[default]
    List,
    Grid,
}

/// The option-level presentation chosen for a list row's leading visual.
///
/// This is resolved from the user's icon and thumbnail preferences; it does
/// not know whether a concrete entry has a thumbnail available.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EffectiveDisplayMode {
    /// Show a thumbnail. Requested thumbnails always win over plain icons.
    Thumbnails,
    /// Show a plain icon. This is the fallback when thumbnails are not requested.
    Icons,
    /// Show no leading visual.
    None,
}

/// Presentation-only list options supplied by the settings popup.
///
/// `show_icons` and `show_thumbnails` are independent preferences. The
/// effective presentation is resolved by `Self::effective_mode()`: thumbnails
/// take precedence whenever requested, and plain icons are the fallback when
/// thumbnails are off. The [`Self::show_icons`] and [`Self::show_thumbnails`]
/// accessors report that resolved mode, not the raw preferences.
///
/// If a requested thumbnail is unavailable for a particular entry, the view
/// should fall back to [`Self::icon_fallback`] (the original icon preference)
/// rather than [`Self::show_icons`], which is already false in thumbnail mode.
///
/// `icon_size_scale` is a dimensionless multiplier on the theme's small text
/// size for the leading visual and on the comfortable row height. The allowed
/// range is owned by `SettingsStore`; this view only rejects non-finite input.
/// Every allowed scale renders a leading visual when one is requested.
/// No colors or pixel values are stored here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayOptions {
    show_icons: bool,
    show_thumbnails: bool,
    show_folder_thumbnails: bool,
    icon_size_scale: f32,
    view_mode: ViewMode,
}

impl Default for DisplayOptions {
    fn default() -> Self {
        Self {
            show_icons: true,
            show_thumbnails: false,
            show_folder_thumbnails: false,
            icon_size_scale: 1.0,
            view_mode: ViewMode::List,
        }
    }
}

impl DisplayOptions {
    pub fn new(
        show_icons: bool,
        show_thumbnails: bool,
        icon_size_scale: f32,
        view_mode: ViewMode,
    ) -> Self {
        Self::with_folder_thumbnails(show_icons, show_thumbnails, true, icon_size_scale, view_mode)
    }

    pub fn with_folder_thumbnails(
        show_icons: bool,
        show_thumbnails: bool,
        show_folder_thumbnails: bool,
        icon_size_scale: f32,
        view_mode: ViewMode,
    ) -> Self {
        Self {
            show_icons,
            show_thumbnails,
            show_folder_thumbnails,
            icon_size_scale: if icon_size_scale.is_finite() {
                icon_size_scale
            } else {
                Self::default().icon_size_scale
            },
            view_mode,
        }
    }

    pub fn view_mode(self) -> ViewMode {
        self.view_mode
    }

    /// Resolve the preferences into the single leading visual to present.
    ///
    /// Thumbnails win whenever requested; icons are used only when thumbnails
    /// are off. Every allowed scale still renders the requested visual so the
    /// list and sidebar stay consistent. This is the source of truth for
    /// precedence.
    pub(crate) fn effective_mode(self) -> EffectiveDisplayMode {
        if self.view_mode == ViewMode::List && self.icon_size_scale < LIST_ICON_VISIBILITY_MIN_SCALE
        {
            return EffectiveDisplayMode::None;
        }
        if self.show_thumbnails {
            EffectiveDisplayMode::Thumbnails
        } else if self.show_icons {
            EffectiveDisplayMode::Icons
        } else {
            EffectiveDisplayMode::None
        }
    }

    /// Whether a plain icon is the effective leading visual.
    ///
    /// Returns false in thumbnail mode even when icons were also requested;
    /// use [`Self::icon_fallback`] for that preference.
    pub fn show_icons(self) -> bool {
        matches!(self.effective_mode(), EffectiveDisplayMode::Icons)
    }

    /// Whether a thumbnail is the effective leading visual.
    pub fn show_thumbnails(self) -> bool {
        matches!(self.effective_mode(), EffectiveDisplayMode::Thumbnails)
    }

    pub fn show_folder_thumbnails(self) -> bool {
        self.show_folder_thumbnails
    }

    /// Whether plain icons are permitted as the per-entry fallback when a
    /// requested thumbnail cannot be produced.
    ///
    /// This preserves the original icon preference independently of
    /// `Self::effective_mode()`, so a view can render an icon when a thumbnail
    /// is unavailable without reintroducing the old "icons always win" bug.
    pub fn icon_fallback(self) -> bool {
        self.show_icons
    }

    pub fn icon_size(self, tokens: &SemanticThemeTokens) -> Pixels {
        tokens.typography.sm.size * self.icon_size_scale
    }

    /// Comfortable row height: body-medium line height plus a full spacing
    /// step. Scaling with the icon preference keeps large-icon rows legible
    /// without shrinking back to the cramped 20 px default.
    pub fn row_height(self, tokens: &SemanticThemeTokens) -> Pixels {
        let scale = self.icon_size_scale.max(1.0);
        (tokens.typography.md.line_height + tokens.spacing.sm) * scale
    }

    /// Grid tiles use a fixed multiple of the same token-derived icon size.
    pub fn grid_icon_size(self, tokens: &SemanticThemeTokens) -> Pixels {
        self.icon_size(tokens) * 2.0
    }

    /// Space between grid tiles, both between columns and between bands.
    pub fn grid_gap(self, tokens: &SemanticThemeTokens) -> Pixels {
        tokens.spacing.md
    }

    /// Minimum tile width before the grid wraps to fewer columns.
    pub fn grid_tile_width(self, tokens: &SemanticThemeTokens) -> Pixels {
        self.grid_icon_size(tokens) + tokens.spacing.xl * 2.0
    }

    /// Height of one virtualized grid band: one image, one label, compact
    /// token padding, and the gap before the next band.
    pub fn grid_row_height(self, tokens: &SemanticThemeTokens) -> Pixels {
        self.grid_icon_size(tokens)
            + tokens.typography.sm.line_height
            + tokens.spacing.xl
            + tokens.spacing.sm
    }

    /// Visible tile height inside a grid band, leaving a full gap between rows.
    pub fn grid_tile_height(self, tokens: &SemanticThemeTokens) -> Pixels {
        (self.grid_row_height(tokens) - self.grid_gap(tokens)).max(Pixels::ZERO)
    }
}

/// Number of tile columns that fit the view area.
pub(crate) fn grid_columns(available: Pixels, tile_width: Pixels, gap: Pixels) -> usize {
    let span = tile_width + gap;
    if span <= Pixels::ZERO {
        return 1;
    }
    (f32::from(available + gap) / f32::from(span))
        .floor()
        .max(1.0) as usize
}

/// Grid columns for a content width measured by the workspace slot.
pub(crate) fn grid_columns_for_width(
    content_width: Pixels,
    options: DisplayOptions,
    tokens: &SemanticThemeTokens,
) -> usize {
    let gap = options.grid_gap(tokens);
    grid_columns(
        content_width - gap,
        options.grid_tile_width(tokens),
        gap,
    )
}

struct IconPathSet {
    folder: &'static str,
    file: &'static str,
    text: &'static str,
    image: &'static str,
    audio: &'static str,
    video: &'static str,
    pdf: &'static str,
    archive: &'static str,
    symlink: &'static str,
    question: &'static str,
}

const LIST_ICON_PATHS: IconPathSet = IconPathSet {
    folder: system_icons::FOLDER_ICON,
    file: system_icons::FILE_ICON,
    text: system_icons::FILE_TEXT_ICON,
    image: system_icons::FILE_IMAGE_ICON,
    audio: system_icons::FILE_AUDIO_ICON,
    video: system_icons::FILE_VIDEO_ICON,
    pdf: system_icons::FILE_PDF_ICON,
    archive: system_icons::FILE_ARCHIVE_ICON,
    symlink: system_icons::FILE_SYMLINK_ICON,
    question: system_icons::FILE_QUESTION_ICON,
};

const GRID_ICON_PATHS: IconPathSet = IconPathSet {
    folder: system_icons::GRID_FOLDER_ICON,
    file: system_icons::GRID_FILE_ICON,
    text: system_icons::GRID_FILE_TEXT_ICON,
    image: system_icons::GRID_FILE_IMAGE_ICON,
    audio: system_icons::GRID_FILE_AUDIO_ICON,
    video: system_icons::GRID_FILE_VIDEO_ICON,
    pdf: system_icons::GRID_FILE_PDF_ICON,
    archive: system_icons::GRID_FILE_ARCHIVE_ICON,
    symlink: system_icons::GRID_FILE_SYMLINK_ICON,
    question: system_icons::GRID_FILE_QUESTION_ICON,
};

fn mime_icon_path(mime: &str) -> Option<SharedString> {
    if mime.is_empty() || mime == "application/octet-stream" || mime == "inode/directory" {
        return None;
    }
    let name: String = mime
        .chars()
        .map(|ch| if ch == '/' { '-' } else { ch })
        .collect();
    system_icons::has_icon(&name).then(|| SharedString::from(format!("system-icons/full/{name}")))
}

/// Virtual asset path for a row's leading visual, derived once from exact
/// kind plus MIME essence. Views only clone this path; loading and formatting
/// stay out of `render_rows`.
fn icon_path_from(kind: EntryKind, mime: &str, name: &str, paths: &IconPathSet) -> SharedString {
    if kind == EntryKind::Directory {
        let lower = name.to_ascii_lowercase();
        let path = match lower.as_str() {
            "documents" => system_icons::FOLDER_DOCUMENTS_ICON,
            "downloads" => system_icons::FOLDER_DOWNLOAD_ICON,
            "music" => system_icons::FOLDER_MUSIC_ICON,
            "pictures" | "photos" => system_icons::FOLDER_PICTURES_ICON,
            "videos" => system_icons::FOLDER_VIDEOS_ICON,
            "desktop" => system_icons::FOLDER_DESKTOP_ICON,
            "home" => system_icons::FOLDER_HOME_ICON,
            _ => paths.folder,
        };
        return SharedString::new_static(path);
    }
    let path = match kind {
        EntryKind::Directory => paths.folder,
        EntryKind::Symlink => paths.symlink,
        EntryKind::Other => paths.question,
        EntryKind::File => {
            if let Some(path) = mime_icon_path(mime) {
                return path;
            }
            match mime {
                mime if mime.starts_with("image/") => paths.image,
                mime if mime.starts_with("audio/") => paths.audio,
                mime if mime.starts_with("video/") => paths.video,
                "application/pdf" => paths.pdf,
                mime if is_archive(mime) => paths.archive,
                mime if is_text(mime) => paths.text,
                _ => paths.file,
            }
        }
    };
    SharedString::new_static(path)
}

/// Archive, package and compressed-stream types share the archive visual
/// when the active theme has no exact MIME icon. This covers the formats a
/// file manager actually meets in a downloads folder (rpm, deb, apk, iso …)
/// instead of painting them as generic text files.
fn is_archive(mime: &str) -> bool {
    matches!(
        mime,
        "application/zip"
            | "application/x-tar"
            | "application/gzip"
            | "application/x-gzip"
            | "application/x-compressed-tar"
            | "application/x-7z-compressed"
            | "application/vnd.rar"
            | "application/x-rar"
            | "application/x-rar-compressed"
            | "application/x-rpm"
            | "application/x-redhat-package-manager"
            | "application/x-deb"
            | "application/x-debian-package"
            | "application/vnd.debian.binary-package"
            | "application/vnd.android.package-archive"
            | "application/x-apk"
            | "application/x-msi"
            | "application/x-iso9660-image"
            | "application/x-cd-image"
            | "application/vnd.appimage"
            | "application/x-appimage"
            | "application/zstd"
            | "application/x-zstd"
            | "application/x-xz"
            | "application/x-bzip2"
            | "application/x-lzma"
            | "application/x-lzip"
            | "application/x-lz4"
            | "application/x-compress"
            | "application/x-archive"
            | "application/x-cpio"
    )
}

fn is_text(mime: &str) -> bool {
    mime.starts_with("text/")
        || matches!(
            mime,
            "application/json"
                | "application/xml"
                | "application/x-yaml"
                | "application/yaml"
                | "application/toml"
                | "application/javascript"
                | "application/x-shellscript"
                | "application/x-perl"
                | "application/x-python"
                | "application/sql"
                | "application/x-httpd-php"
                | "application/x-desktop"
        )
}

pub(crate) fn icon_path(kind: EntryKind, mime: &str, name: &str) -> SharedString {
    icon_path_from(kind, mime, name, &LIST_ICON_PATHS)
}

/// Grid tiles use a separate full-color-only icon set so an icon that exists
/// only as a theme's symbolic asset cannot leak into large artwork.
pub(crate) fn grid_icon_path(kind: EntryKind, mime: &str, name: &str) -> SharedString {
    icon_path_from(kind, mime, name, &GRID_ICON_PATHS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_scale_keeps_the_settings_range() {
        // The settings store owns the range; the view must not narrow it.
        let small = DisplayOptions::new(true, false, 0.5, ViewMode::List);
        assert_eq!(small.icon_size_scale, 0.5);
        let large = DisplayOptions::new(true, false, 2.5, ViewMode::List);
        assert_eq!(large.icon_size_scale, 2.5);
        assert_eq!(
            DisplayOptions::new(true, false, f32::NAN, ViewMode::List).icon_size_scale,
            DisplayOptions::default().icon_size_scale
        );
    }

    #[test]
    fn view_mode_is_preserved_in_display_options() {
        assert_eq!(DisplayOptions::default().view_mode(), ViewMode::List);
        let options = DisplayOptions::new(true, false, 1.0, ViewMode::Grid);
        assert_eq!(options.view_mode(), ViewMode::Grid);
    }

    #[test]
    fn list_icons_are_hidden_below_the_visibility_threshold() {
        let hidden = DisplayOptions::new(true, false, 0.5, ViewMode::List);
        assert_eq!(hidden.effective_mode(), EffectiveDisplayMode::None);
        assert!(!hidden.show_icons());
        assert!(!hidden.show_thumbnails());

        let visible = DisplayOptions::new(true, false, 0.6, ViewMode::List);
        assert_eq!(visible.effective_mode(), EffectiveDisplayMode::Icons);
        assert!(visible.show_icons());

        let thumbnails_hidden = DisplayOptions::new(true, true, 0.5, ViewMode::List);
        assert_eq!(
            thumbnails_hidden.effective_mode(),
            EffectiveDisplayMode::None
        );
        assert!(!thumbnails_hidden.show_thumbnails());
    }

    #[test]
    fn grid_keeps_icons_at_every_allowed_scale() {
        let smallest = DisplayOptions::new(true, false, 0.5, ViewMode::Grid);
        assert_eq!(smallest.effective_mode(), EffectiveDisplayMode::Icons);
        assert!(smallest.show_icons());

        let largest = DisplayOptions::new(true, false, 2.5, ViewMode::Grid);
        assert_eq!(largest.effective_mode(), EffectiveDisplayMode::Icons);
        assert!(largest.show_icons());
    }

    #[test]
    fn thumbnails_take_precedence_over_icons() {
        let options = DisplayOptions::new(true, true, 1.0, ViewMode::List);
        assert_eq!(options.effective_mode(), EffectiveDisplayMode::Thumbnails);
        assert!(options.show_thumbnails());
        assert!(!options.show_icons());
    }

    #[test]
    fn icons_are_the_fallback_when_thumbnails_are_off() {
        let options = DisplayOptions::new(true, false, 1.0, ViewMode::List);
        assert_eq!(options.effective_mode(), EffectiveDisplayMode::Icons);
        assert!(options.show_icons());
        assert!(!options.show_thumbnails());
    }

    #[test]
    fn no_leading_visual_when_both_preferences_are_off() {
        let options = DisplayOptions::new(false, false, 1.0, ViewMode::List);
        assert_eq!(options.effective_mode(), EffectiveDisplayMode::None);
        assert!(!options.show_icons());
        assert!(!options.show_thumbnails());
    }

    #[test]
    fn icon_fallback_survives_thumbnail_precedence() {
        let options = DisplayOptions::new(true, true, 1.0, ViewMode::List);
        assert!(!options.show_icons());
        assert!(options.icon_fallback());
    }

    #[test]
    fn thumbnail_only_mode_has_no_icon_fallback() {
        let options = DisplayOptions::new(false, true, 1.0, ViewMode::List);
        assert_eq!(options.effective_mode(), EffectiveDisplayMode::Thumbnails);
        assert!(!options.icon_fallback());
    }

    #[test]
    fn grid_columns_fit_the_available_width() {
        let gap = gpui::px(12.);
        let tile = gpui::px(100.);
        assert_eq!(grid_columns(gpui::px(0.), tile, gap), 1);
        assert_eq!(grid_columns(gpui::px(112.), tile, gap), 1);
        assert_eq!(grid_columns(gpui::px(224.), tile, gap), 2);
        assert_eq!(grid_columns(gpui::px(336.), tile, gap), 3);
    }

    #[test]
    fn grid_columns_follow_token_geometry_as_width_changes() {
        let tokens = SemanticThemeTokens::default();
        let options = DisplayOptions::new(true, false, 1.0, ViewMode::Grid);
        let tile = options.grid_tile_width(&tokens);
        let gap = options.grid_gap(&tokens);
        let pitch = tile + gap;
        assert_eq!(
            grid_columns_for_width(gpui::px(0.), options, &tokens),
            1
        );
        assert_eq!(
            grid_columns_for_width(tile + gap, options, &tokens),
            1
        );
        assert_eq!(
            grid_columns_for_width(tile + gap + pitch, options, &tokens),
            2
        );
        assert_eq!(
            grid_columns_for_width(tile + gap + pitch * 2.0, options, &tokens),
            3
        );
    }

    #[test]
    fn row_icons_are_selected_from_kind_and_mime() {
        let path = |kind, mime, name| icon_path(kind, mime, name);
        assert_eq!(
            path(EntryKind::Directory, "", ""),
            SharedString::new_static(system_icons::FOLDER_ICON)
        );
        assert_eq!(
            path(EntryKind::Symlink, "text/plain", ""),
            SharedString::new_static(system_icons::FILE_SYMLINK_ICON)
        );
        assert_eq!(
            path(EntryKind::Other, "", ""),
            SharedString::new_static(system_icons::FILE_QUESTION_ICON)
        );
        assert_eq!(
            path(EntryKind::File, "image/png", ""),
            SharedString::new_static(system_icons::FILE_IMAGE_ICON)
        );
        assert_eq!(
            path(EntryKind::File, "audio/ogg", ""),
            SharedString::new_static(system_icons::FILE_AUDIO_ICON)
        );
        assert_eq!(
            path(EntryKind::File, "video/mp4", ""),
            SharedString::new_static(system_icons::FILE_VIDEO_ICON)
        );
        assert_eq!(
            path(EntryKind::File, "application/pdf", ""),
            SharedString::new_static(system_icons::FILE_PDF_ICON)
        );
        assert_eq!(
            path(EntryKind::File, "application/zip", ""),
            SharedString::new_static(system_icons::FILE_ARCHIVE_ICON)
        );
        assert_eq!(
            path(EntryKind::File, "application/x-rpm", ""),
            SharedString::new_static(system_icons::FILE_ARCHIVE_ICON)
        );
        assert_eq!(
            path(EntryKind::File, "application/vnd.debian.binary-package", ""),
            SharedString::new_static(system_icons::FILE_ARCHIVE_ICON)
        );
        assert_eq!(
            path(EntryKind::File, "application/json", ""),
            SharedString::new_static(system_icons::FILE_TEXT_ICON)
        );
        assert_eq!(
            path(EntryKind::File, "text/plain", ""),
            SharedString::new_static(system_icons::FILE_TEXT_ICON)
        );
        assert_eq!(
            path(EntryKind::File, "application/octet-stream", ""),
            SharedString::new_static(system_icons::FILE_ICON)
        );
    }

    #[test]
    fn grid_icons_use_the_full_color_only_path_set() {
        let path = |kind, mime, name| grid_icon_path(kind, mime, name);
        assert_eq!(
            path(EntryKind::Directory, "", ""),
            SharedString::new_static(system_icons::GRID_FOLDER_ICON)
        );
        assert_eq!(
            path(EntryKind::Symlink, "text/plain", ""),
            SharedString::new_static(system_icons::GRID_FILE_SYMLINK_ICON)
        );
        assert_eq!(
            path(EntryKind::File, "image/png", ""),
            SharedString::new_static(system_icons::GRID_FILE_IMAGE_ICON)
        );
        assert_eq!(
            path(EntryKind::File, "audio/ogg", ""),
            SharedString::new_static(system_icons::GRID_FILE_AUDIO_ICON)
        );
        assert_eq!(
            path(EntryKind::File, "video/mp4", ""),
            SharedString::new_static(system_icons::GRID_FILE_VIDEO_ICON)
        );
        assert_eq!(
            path(EntryKind::File, "application/pdf", ""),
            SharedString::new_static(system_icons::GRID_FILE_PDF_ICON)
        );
        assert_eq!(
            path(EntryKind::File, "application/zip", ""),
            SharedString::new_static(system_icons::GRID_FILE_ARCHIVE_ICON)
        );
        assert_eq!(
            path(EntryKind::File, "text/plain", ""),
            SharedString::new_static(system_icons::GRID_FILE_TEXT_ICON)
        );
        assert_eq!(
            path(EntryKind::File, "application/octet-stream", ""),
            SharedString::new_static(system_icons::GRID_FILE_ICON)
        );
    }
}
