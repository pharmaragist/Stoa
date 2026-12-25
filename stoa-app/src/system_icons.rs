use std::{
    borrow::Cow,
    collections::HashMap,
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
    sync::{
        OnceLock, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};

use freedesktop_icons::lookup;
use gpui::{App, AssetSource, Global, Hsla, ImageSource, Resource, Result, SharedString};
use gpui_kit_assets::AllAssets;
use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;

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
pub const SIDEBAR_USER_HOME_ICON: &str = "system-icons/symbolic/user-home-symbolic";
pub const SIDEBAR_FRAME_ICON: &str = "system-icons/symbolic/user-desktop-symbolic";
pub const SIDEBAR_FOLDER_DOCUMENTS_ICON: &str =
    "system-icons/symbolic/folder-documents-symbolic";
pub(crate) const SIDEBAR_FOLDER_TEMPLATES_ICON: &str =
    "system-icons/symbolic/folder-templates-symbolic";
pub const SIDEBAR_FOLDER_DOWNLOAD_ICON: &str =
    "system-icons/symbolic/folder-download-symbolic";
pub const SIDEBAR_FOLDER_MUSIC_ICON: &str = "system-icons/symbolic/folder-music-symbolic";
pub const SIDEBAR_GALLERY_ICON: &str = "system-icons/symbolic/folder-pictures-symbolic";
pub const SIDEBAR_FOLDER_VIDEOS_ICON: &str = "system-icons/symbolic/folder-videos-symbolic";
pub(crate) const SIDEBAR_FOLDER_ICON: &str = "system-icons/symbolic/folder-symbolic";
pub const SIDEBAR_HARD_DRIVE_ICON: &str = "system-icons/symbolic/drive-harddisk-symbolic";
pub(crate) const SIDEBAR_TRASH_ICON: &str = "system-icons/symbolic/user-trash-symbolic";
pub(crate) const SIDEBAR_USB_DRIVE_ICON: &str =
    "system-icons/symbolic/drive-removable-media-symbolic";
pub(crate) const SIDEBAR_NETWORK_DRIVE_ICON: &str = "system-icons/symbolic/folder-remote-symbolic";
pub(crate) const SIDEBAR_EJECT_ICON: &str = "system-icons/symbolic/media-eject-symbolic";
pub(crate) const SIDEBAR_KDE_DEVICE_ICON: &str = "system-icons/symbolic/smartphone-symbolic";

const MAX_ICON_CACHE_ENTRIES: usize = 512;
const MAX_HAS_ICON_ENTRIES: usize = 1024;
const MAX_VERSIONED_PATH_ENTRIES: usize = 512;

fn insert_bounded<K: Eq + std::hash::Hash, V>(
    map: &mut HashMap<K, V>,
    max_entries: usize,
    key: K,
    value: V,
) {
    if map.len() >= max_entries && !map.contains_key(&key) {
        map.clear();
    }
    map.insert(key, value);
}

static CACHE: OnceLock<RwLock<HashMap<String, Option<Vec<u8>>>>> = OnceLock::new();
static HAS_ICON: OnceLock<RwLock<HashMap<String, bool>>> = OnceLock::new();
static PALETTE: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();
static VERSIONED_PATHS: OnceLock<RwLock<HashMap<SharedString, SharedString>>> = OnceLock::new();
static KDE_THEME: OnceLock<RwLock<Option<String>>> = OnceLock::new();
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
    invalidate_icons(cx);
}

/// Published whenever icons must reload. Views that draw system icons observe
/// it and repaint themselves, so a theme change never touches the whole window.
pub struct IconTheme;

impl Global for IconTheme {}

/// Drop every processed SVG, resolved icon path, and decoded image so the next
/// paint reads icons again with the current palette and theme, then publish the
/// new generation to the icon-drawing views.
fn invalidate_icons(cx: &mut App) {
    ICON_GENERATION.fetch_add(1, Ordering::Relaxed);

    if let Some(names) = HAS_ICON.get() {
        names.write().unwrap().clear();
    }

    let versioned = {
        let paths = VERSIONED_PATHS.get_or_init(|| RwLock::new(HashMap::new()));
        std::mem::take(&mut *paths.write().unwrap())
    };
    for path in versioned.into_values() {
        ImageSource::Resource(Resource::Embedded(path)).remove_asset(cx);
    }

    let cached = {
        let cache = CACHE.get_or_init(|| RwLock::new(HashMap::new()));
        std::mem::take(&mut *cache.write().unwrap())
    };
    for spec in cached.into_keys() {
        let path: SharedString = format!("{PREFIX}{spec}").into();
        ImageSource::Resource(Resource::Embedded(path)).remove_asset(cx);
    }

    cx.set_global(IconTheme);
}

fn kde_icon_theme() -> Option<String> {
    crate::kde::value("Icons", "Theme")
}

fn stored_theme() -> Option<String> {
    KDE_THEME
        .get_or_init(|| RwLock::new(kde_icon_theme()))
        .read()
        .unwrap()
        .clone()
}

/// Store a freshly read KDE theme and reload the icons when it changed.
fn apply_icon_theme(cx: &mut App, theme: Option<String>) {
    let state = KDE_THEME.get_or_init(|| RwLock::new(None));
    {
        let mut current = state.write().unwrap();
        if *current == theme {
            return;
        }
        *current = theme;
    }
    invalidate_icons(cx);
}

/// Apply an app-level icon theme override (`None` falls back to KDE's theme).
pub fn set_icon_theme_override(cx: &mut App, theme: Option<String>) {
    let resolved = theme.or_else(kde_icon_theme);
    apply_icon_theme(cx, resolved);
}

/// Return the currently active icon theme name.
pub fn current_icon_theme() -> Option<String> {
    stored_theme()
}

/// Scan standard XDG icon directories for installed themes containing `index.theme`.
pub fn installed_icon_themes() -> Vec<String> {
    let mut roots = vec![std::path::PathBuf::from("/usr/share/icons")];
    if let Some(data) = dirs::data_local_dir() {
        roots.push(data.join("icons"));
    }
    if let Some(home) = dirs::home_dir() {
        roots.push(home.join(".icons"));
    }
    let mut themes = std::collections::BTreeSet::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && path.join("index.theme").is_file() {
                if let Some(name) = entry.file_name().to_str() {
                    if !name.starts_with('.') && name != "default" {
                        themes.insert(name.to_string());
                    }
                }
            }
        }
    }
    themes.into_iter().collect()
}

/// Watch the directory that holds `kdeglobals`. KDE rewrites the file in place
/// or through a rename, so the parent directory is watched and events are
/// filtered by file name. A changed `[Icons] Theme=` drops the icon caches and
/// repaints only the views that draw icons.
fn watch_icon_theme(cx: &mut App) {
    let Some(path) = crate::kde::path() else {
        return;
    };
    let Some(parent) = path.parent().map(Path::to_path_buf) else {
        return;
    };
    let Some(target) = path.file_name().map(OsString::from) else {
        return;
    };

    cx.spawn(async move |cx| {
        let (tx, mut rx) = mpsc::unbounded_channel::<()>();
        let _watcher = cx.background_executor().spawn(async move {
            let watcher = RecommendedWatcher::new(
                move |result: notify::Result<Event>| {
                    if let Ok(event) = result
                        && relevant(&event, &target)
                    {
                        let _ = tx.send(());
                    }
                },
                Config::default().with_follow_symlinks(false),
            );
            let Ok(mut watcher) = watcher else {
                return;
            };
            if watcher.watch(&parent, RecursiveMode::NonRecursive).is_err() {
                return;
            }
            std::future::pending::<()>().await;
        });

        while rx.recv().await.is_some() {
            // KDE rewrites `kdeglobals` several times for one settings change
            // (and again on unrelated saves). Coalesce the burst so the user
            // sees one settled relayout instead of a series of font hiccups.
            while rx.try_recv().is_ok() {}
            cx.background_executor()
                .timer(std::time::Duration::from_millis(120))
                .await;
            while rx.try_recv().is_ok() {}
            let theme = cx
                .background_executor()
                .spawn(async { kde_icon_theme() })
                .await;
            cx.update(|cx| {
                apply_icon_theme(cx, theme);
            });
        }
    })
    .detach();
}

fn relevant(event: &Event, target: &OsStr) -> bool {
    !event.kind.is_access()
        && (event.paths.is_empty()
            || event
                .paths
                .iter()
                .any(|path| path.file_name() == Some(target)))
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

    if let (Some(style_start), Some(style_end)) = (svg.find("<style"), svg.find("</style>"))
        && let Some(tag_close) = svg[style_start..style_end].find('>')
    {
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
                    if let Some((prop, val)) = decl.split_once(':')
                        && prop.trim() == "color"
                    {
                        scheme_colors
                            .entry(class_name.trim().to_owned())
                            .or_insert_with(|| val.trim().to_owned());
                    }
                }
            }
        }
        svg_no_style = format!("{}{}", &svg[..style_start], &svg[style_end + 8..]);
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
        if rest.starts_with("<!--")
            && let Some(end) = rest.find("-->")
        {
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
        let resolved_path = stored_theme().and_then(|theme| {
            let theme = theme.as_str();
            if symbolic_only {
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
            }
        });

        let bytes = resolved_path.and_then(|p| {
            let is_svg = p.extension().and_then(|e| e.to_str()) == Some("svg");
            let raw = fs::read(p).ok()?;
            if is_svg {
                Some(process_svg(raw, symbolic_only, palette()))
            } else {
                Some(raw)
            }
        });

        insert_bounded(
            &mut cache.write().unwrap(),
            MAX_ICON_CACHE_ENTRIES,
            spec.to_owned(),
            bytes.clone(),
        );

        Ok(Some(match bytes {
            Some(b) if !b.is_empty() => Cow::Owned(b),
            _ => Cow::Borrowed(FALLBACK_SVG),
        }))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        AllAssets.list(path)
    }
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
    insert_bounded(&mut cache, MAX_VERSIONED_PATH_ENTRIES, path.into(), versioned.clone());
    versioned
}

/// Whether the active KDE theme actually ships `name`. File rows use this to
/// pick a specific MIME icon only when it exists, instead of falling back to
/// the generic outline asset. Called from row preparation, not render.
pub fn has_icon(name: &str) -> bool {
    // Unit tests assert the kind-based fallback and must not depend on which
    // icon theme the developer's desktop happens to use.
    if cfg!(test) {
        return false;
    }
    let cache = HAS_ICON.get_or_init(|| RwLock::new(HashMap::new()));
    if let Some(found) = cache.read().unwrap().get(name) {
        return *found;
    }
    let found = stored_theme().is_some_and(|theme| {
        lookup(name)
            .with_theme(theme.as_str())
            .with_size(64)
            .with_cache()
            .find()
            .is_some()
    });
    insert_bounded(&mut cache.write().unwrap(), MAX_HAS_ICON_ENTRIES, name.to_owned(), found);
    found
}

pub fn install(cx: &mut gpui::App) {
    *KDE_THEME.get_or_init(|| RwLock::new(None)).write().unwrap() = kde_icon_theme();
    gpui_component::set_icon_resolver(cx, |path, _| {
        path.starts_with(PREFIX).then(|| versioned_icon(path))
    });
    watch_icon_theme(cx);
}

pub fn desktop_icon(path: &std::path::Path) -> Option<String> {
    let entry = freedesktop_desktop_entry::DesktopEntry::from_path(path, None::<&[&str]>).ok()?;
    entry.icon().map(str::to_owned)
}

/// Resolves a desktop-entry icon name to an image resource. Absolute icon
/// paths are used as-is; theme names are looked up through the same KDE icon
/// source as the file list.
pub fn icon_resource(icon: &str) -> Resource {
    if Path::new(icon).is_absolute() {
        Resource::Path(std::sync::Arc::from(PathBuf::from(icon)))
    } else {
        Resource::Embedded(SharedString::from(format!("{PREFIX}full/{icon}")))
    }
}

