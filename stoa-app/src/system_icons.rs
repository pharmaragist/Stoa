use std::{
    borrow::Cow,
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::{
        OnceLock, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};

use freedesktop_icons::lookup;
use gpui::{App, AssetSource, Hsla, ImageSource, Resource, Result, SharedString};
use gpui_kit_assets::AllAssets;

use crate::theme::ColorRoles;

const PREFIX: &str = "system-icons/";
const FALLBACK_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="3" y="3" width="18" height="18" rx="2" fill="none" stroke="currentColor" stroke-width="2"/></svg>"#;

pub(crate) const FOLDER_ICON: &str = "system-icons/full/folder";
pub(crate) const FILE_ICON: &str = "system-icons/full/text-x-generic";
pub(crate) const FILE_TEXT_ICON: &str = "system-icons/full/text-x-generic";
pub(crate) const FILE_IMAGE_ICON: &str = "system-icons/full/image-x-generic";
pub(crate) const FILE_AUDIO_ICON: &str = "system-icons/full/audio-x-generic";
pub(crate) const FILE_VIDEO_ICON: &str = "system-icons/full/video-x-generic";
pub(crate) const FILE_PDF_ICON: &str = "system-icons/full/application-pdf";
pub(crate) const FILE_ARCHIVE_ICON: &str = "system-icons/full/application-zip";
pub(crate) const FILE_SYMLINK_ICON: &str = "system-icons/full/inode-symlink";
pub(crate) const FILE_QUESTION_ICON: &str = "system-icons/full/dialog-question";
pub(crate) const FOLDER_DOCUMENTS_ICON: &str = "system-icons/full/folder-documents";
pub(crate) const FOLDER_DOWNLOAD_ICON: &str = "system-icons/full/folder-download";
pub(crate) const FOLDER_MUSIC_ICON: &str = "system-icons/full/folder-music";
pub(crate) const FOLDER_PICTURES_ICON: &str = "system-icons/full/folder-pictures";
pub(crate) const FOLDER_VIDEOS_ICON: &str = "system-icons/full/folder-videos";
pub(crate) const FOLDER_DESKTOP_ICON: &str = "system-icons/full/user-desktop";
pub(crate) const FOLDER_HOME_ICON: &str = "system-icons/full/user-home";
pub(crate) const GRID_FOLDER_ICON: &str = FOLDER_ICON;
pub(crate) const GRID_FILE_ICON: &str = FILE_ICON;
pub(crate) const GRID_FILE_TEXT_ICON: &str = FILE_TEXT_ICON;
pub(crate) const GRID_FILE_IMAGE_ICON: &str = FILE_IMAGE_ICON;
pub(crate) const GRID_FILE_AUDIO_ICON: &str = FILE_AUDIO_ICON;
pub(crate) const GRID_FILE_VIDEO_ICON: &str = FILE_VIDEO_ICON;
pub(crate) const GRID_FILE_PDF_ICON: &str = FILE_PDF_ICON;
pub(crate) const GRID_FILE_ARCHIVE_ICON: &str = FILE_ARCHIVE_ICON;
pub(crate) const GRID_FILE_SYMLINK_ICON: &str = FILE_SYMLINK_ICON;
pub(crate) const GRID_FILE_QUESTION_ICON: &str = FILE_QUESTION_ICON;
pub(crate) const SIDEBAR_USER_HOME_ICON: &str = "system-icons/symbolic/user-home-symbolic";
pub(crate) const SIDEBAR_FRAME_ICON: &str = "system-icons/symbolic/user-desktop-symbolic";
pub(crate) const SIDEBAR_FOLDER_DOCUMENTS_ICON: &str =
    "system-icons/symbolic/folder-documents-symbolic";
pub(crate) const SIDEBAR_FOLDER_DOWNLOAD_ICON: &str =
    "system-icons/symbolic/folder-download-symbolic";
pub(crate) const SIDEBAR_FOLDER_MUSIC_ICON: &str = "system-icons/symbolic/folder-music-symbolic";
pub(crate) const SIDEBAR_GALLERY_ICON: &str = "system-icons/symbolic/folder-pictures-symbolic";
pub(crate) const SIDEBAR_FOLDER_VIDEOS_ICON: &str = "system-icons/symbolic/folder-videos-symbolic";
pub(crate) const SIDEBAR_FOLDER_ICON: &str = "system-icons/symbolic/folder-symbolic";
pub(crate) const SIDEBAR_HARD_DRIVE_ICON: &str = "system-icons/symbolic/drive-harddisk-symbolic";
pub(crate) const SIDEBAR_STAR_ICON: &str = "system-icons/symbolic/starred-symbolic";
pub(crate) const SIDEBAR_TRASH_ICON: &str = "system-icons/symbolic/user-trash-symbolic";
pub(crate) const SIDEBAR_USB_DRIVE_ICON: &str =
    "system-icons/symbolic/drive-removable-media-symbolic";
pub(crate) const SIDEBAR_NETWORK_DRIVE_ICON: &str = "system-icons/symbolic/folder-remote-symbolic";
pub(crate) const SIDEBAR_EJECT_ICON: &str = "system-icons/symbolic/media-eject-symbolic";

static CACHE: OnceLock<RwLock<HashMap<String, Option<Vec<u8>>>>> = OnceLock::new();
static PALETTE: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();
static VERSIONED_PATHS: OnceLock<RwLock<HashMap<SharedString, SharedString>>> = OnceLock::new();
static ICON_GENERATION: AtomicU64 = AtomicU64::new(0);

pub struct SystemIcons;

fn hex_color(color: Hsla) -> String {
    let rgba = u32::from(gpui::Rgba::from(color));
    format!("#{:06x}", rgba >> 8)
}

fn palette_from(colors: &ColorRoles) -> HashMap<String, String> {
    HashMap::from([
        (
            "ColorScheme-Text".to_owned(),
            hex_color(colors.on_surface()),
        ),
        (
            "ColorScheme-Background".to_owned(),
            hex_color(colors.surface()),
        ),
        (
            "ColorScheme-Highlight".to_owned(),
            hex_color(colors.primary()),
        ),
        (
            "ColorScheme-HighlightedText".to_owned(),
            hex_color(colors.on_primary()),
        ),
    ])
}

fn palette() -> HashMap<String, String> {
    PALETTE
        .get_or_init(|| RwLock::new(HashMap::new()))
        .read()
        .unwrap()
        .clone()
}

/// Rebuild the icon palette from the active Stoa theme tokens and drop every
/// processed SVG plus its decoded image so the next paint uses the new colors.
pub fn sync_theme(cx: &mut App, colors: &ColorRoles) {
    let next = palette_from(colors);
    let palette = PALETTE.get_or_init(|| RwLock::new(HashMap::new()));
    {
        let mut current = palette.write().unwrap();
        if *current == next {
            return;
        }
        *current = next;
    }

    ICON_GENERATION.fetch_add(1, Ordering::Relaxed);
    if let Some(versioned) = VERSIONED_PATHS.get() {
        versioned.write().unwrap().clear();
    }

    let cached = {
        let cache = CACHE.get_or_init(|| RwLock::new(HashMap::new()));
        std::mem::take(&mut *cache.write().unwrap())
    };
    for spec in cached.into_keys() {
        let path: SharedString = format!("{PREFIX}{spec}").into();
        ImageSource::Resource(Resource::Embedded(path)).remove_asset(cx);
    }
}

fn kdeglobals_content() -> Option<String> {
    let config_dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".config")))?;
    fs::read_to_string(config_dir.join("kdeglobals")).ok()
}

fn kde_icon_theme() -> Option<String> {
    let content = kdeglobals_content()?;
    let mut in_icons = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_icons = trimmed == "[Icons]";
        } else if in_icons {
            if let Some(theme) = trimmed.strip_prefix("Theme=") {
                let theme = theme.trim();
                if !theme.is_empty() {
                    return Some(theme.to_owned());
                }
            }
        }
    }
    None
}

fn active_themes() -> &'static [String] {
    static THEMES: OnceLock<Vec<String>> = OnceLock::new();
    THEMES.get_or_init(|| {
        let mut themes = Vec::new();
        if let Some(kde) = kde_icon_theme() {
            themes.push(kde);
        }
        if let Some(gtk) = freedesktop_icons::default_theme_gtk() {
            if !themes.contains(&gtk) {
                themes.push(gtk);
            }
        }
        for fallback in ["breeze-dark", "breeze", "hicolor"] {
            if !themes.iter().any(|t| t == fallback) {
                themes.push(fallback.to_owned());
            }
        }
        themes
    })
}

fn process_svg(
    bytes: Vec<u8>,
    symbolic: bool,
    mut scheme_colors: HashMap<String, String>,
) -> Vec<u8> {
    let Ok(svg) = String::from_utf8(bytes) else {
        return Vec::new();
    };
    if !svg.contains("ColorScheme-") && !svg.contains("currentColor") {
        return svg.into_bytes();
    }

    let mut svg_no_style = svg.clone();

    if let (Some(style_start), Some(style_end)) = (svg.find("<style"), svg.find("</style>")) {
        if let Some(tag_close) = svg[style_start..style_end].find('>') {
            let css = &svg[style_start + tag_close + 1..style_end];
            for rule in css.split('}') {
                let Some((selector, body)) = rule.split_once('{') else {
                    continue;
                };
                for sel in selector.split(',') {
                    let Some(class_name) = sel.trim().strip_prefix('.') else {
                        continue;
                    };
                    for decl in body.split(';') {
                        if let Some((prop, val)) = decl.split_once(':') {
                            if prop.trim() == "color" {
                                scheme_colors
                                    .entry(class_name.trim().to_owned())
                                    .or_insert_with(|| val.trim().to_owned());
                            }
                        }
                    }
                }
            }
            svg_no_style = format!("{}{}", &svg[..style_start], &svg[style_end + 8..]);
        }
    }

    if symbolic {
        scheme_colors.insert("ColorScheme-Text".to_owned(), "currentColor".to_owned());
    }

    let mut out = String::with_capacity(svg_no_style.len());
    let mut chars = svg_no_style.char_indices().peekable();
    let mut last = 0;

    while let Some((idx, ch)) = chars.next() {
        if ch != '<' {
            continue;
        }
        out.push_str(&svg_no_style[last..idx]);

        let rest = &svg_no_style[idx..];
        if rest.starts_with("<!--") {
            if let Some(end) = rest.find("-->") {
                let end_idx = idx + end + 3;
                out.push_str(&svg_no_style[idx..end_idx]);
                last = end_idx;
                while let Some(&(i, _)) = chars.peek() {
                    if i < end_idx {
                        chars.next();
                    } else {
                        break;
                    }
                }
                continue;
            }
        }

        let Some(gt_rel) = rest.find('>') else {
            out.push_str(rest);
            last = svg_no_style.len();
            break;
        };

        let tag_full = &rest[..=gt_rel];
        let end_idx = idx + gt_rel + 1;
        last = end_idx;
        while let Some(&(i, _)) = chars.peek() {
            if i < end_idx {
                chars.next();
            } else {
                break;
            }
        }

        if tag_full.starts_with("</") || tag_full.starts_with("<?") || tag_full.starts_with("<!") {
            out.push_str(tag_full);
            continue;
        }

        let tag_name = tag_full[1..tag_full.len() - 1]
            .trim_end_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("");

        let mut matched_color: Option<&str> = None;
        for (class_name, color) in &scheme_colors {
            if tag_full.contains(class_name.as_str()) {
                matched_color = Some(color.as_str());
                break;
            }
        }

        let fallback_color = if symbolic {
            "currentColor"
        } else {
            scheme_colors
                .get("ColorScheme-Text")
                .map(String::as_str)
                .unwrap_or("currentColor")
        };
        let color = matched_color.unwrap_or(fallback_color);

        let mut rewritten = tag_full.replace("currentColor", color);

        let is_drawable = matches!(
            tag_name,
            "path" | "rect" | "circle" | "ellipse" | "polygon" | "polyline" | "line" | "g" | "use"
        );
        if is_drawable
            && matched_color.is_some()
            && !rewritten.contains("fill=")
            && !rewritten.contains("fill:")
            && !rewritten.contains("stroke=")
            && !rewritten.contains("stroke:")
        {
            if let Some(close_pos) = rewritten.rfind("/>") {
                rewritten.insert_str(close_pos, &format!(" fill=\"{color}\""));
            } else if let Some(close_pos) = rewritten.rfind('>') {
                rewritten.insert_str(close_pos, &format!(" fill=\"{color}\""));
            }
        }

        out.push_str(&rewritten);
    }
    out.push_str(&svg_no_style[last..]);
    out.into_bytes()
}

impl AssetSource for SystemIcons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let Some(spec) = path.strip_prefix(PREFIX) else {
            return AllAssets.load(path);
        };
        let spec = spec.split('?').next().unwrap_or(spec);

        let cache = CACHE.get_or_init(|| RwLock::new(HashMap::new()));
        if let Some(cached) = cache.read().unwrap().get(spec) {
            return Ok(Some(match cached {
                Some(bytes) => Cow::Owned(bytes.clone()),
                None => Cow::Borrowed(FALLBACK_SVG),
            }));
        }

        let (symbolic_only, name) = match spec.split_once('/') {
            Some(("symbolic", n)) => (true, n),
            Some(("full", n)) | Some((_, n)) => (false, n),
            None => (false, spec),
        };

        let symbolic_name = if symbolic_only && !name.ends_with("-symbolic") {
            Cow::Owned(format!("{name}-symbolic"))
        } else {
            Cow::Borrowed(name)
        };
        let base_name = name.strip_suffix("-symbolic").unwrap_or(name);
        let mut resolved_path = None;
        for theme in active_themes() {
            let theme = theme.as_str();
            let candidate = if symbolic_only {
                lookup(&symbolic_name)
                    .with_theme(theme)
                    .with_size(24)
                    .with_cache()
                    .find()
                    .or_else(|| {
                        lookup(base_name)
                            .with_theme(theme)
                            .with_size(22)
                            .with_cache()
                            .find()
                    })
            } else {
                lookup(name)
                    .with_theme(theme)
                    .with_size(64)
                    .with_cache()
                    .find()
            };
            if candidate.is_some() {
                resolved_path = candidate;
                break;
            }
        }

        let bytes = resolved_path.and_then(|p| {
            let is_svg = p.extension().and_then(|e| e.to_str()) == Some("svg");
            let raw = fs::read(p).ok()?;
            if is_svg {
                Some(process_svg(raw, symbolic_only, palette()))
            } else {
                Some(raw)
            }
        });

        cache
            .write()
            .unwrap()
            .insert(spec.to_owned(), bytes.clone());

        Ok(Some(match bytes {
            Some(b) if !b.is_empty() => Cow::Owned(b),
            _ => Cow::Borrowed(FALLBACK_SVG),
        }))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        AllAssets.list(path)
    }
}

pub fn spawn_discovery() -> std::thread::JoinHandle<()> {
    std::thread::spawn(|| {})
}

fn versioned_icon(path: &str) -> SharedString {
    let cache = VERSIONED_PATHS.get_or_init(|| RwLock::new(HashMap::new()));
    if let Some(versioned) = cache.read().unwrap().get(path) {
        return versioned.clone();
    }

    let mut cache = cache.write().unwrap();
    if let Some(versioned) = cache.get(path) {
        return versioned.clone();
    }
    let versioned: SharedString =
        format!("{path}?v={}", ICON_GENERATION.load(Ordering::Relaxed)).into();
    cache.insert(path.into(), versioned.clone());
    versioned
}

pub fn install(cx: &mut gpui::App) {
    gpui_component::set_icon_resolver(cx, |path, _| {
        path.starts_with(PREFIX).then(|| versioned_icon(path))
    });
}

pub fn icon_bytes(path: &str) -> Vec<u8> {
    SystemIcons
        .load(path)
        .ok()
        .flatten()
        .map(Cow::into_owned)
        .unwrap_or_else(|| FALLBACK_SVG.to_vec())
}

pub fn desktop_icon(path: &std::path::Path) -> Option<String> {
    let entry = freedesktop_desktop_entry::DesktopEntry::from_path(path, None::<&[&str]>).ok()?;
    entry.icon().map(str::to_owned)
}

pub fn desktop_exec(path: &std::path::Path) -> Option<Vec<String>> {
    let entry = freedesktop_desktop_entry::DesktopEntry::from_path(path, None::<&[&str]>).ok()?;
    entry.parse_exec().ok()
}
