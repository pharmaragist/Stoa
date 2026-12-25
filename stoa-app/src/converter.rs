//! Universal file converter backend.
//!
//! Probes available system conversion engines once (`ffmpeg`, `magick`/`convert`,
//! `pdftoppm`, `gs`, `7z`, `tar`, `zip`, `unzip`, `pandoc`, `libreoffice`/`soffice`,
//! `inkscape`) and combines them with built-in Rust converters (`image` crate,
//! text/HTML/CSV/TSV/Base64) so virtually any file can be converted to another
//! format off the foreground thread.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// Broad media/file category used for grouping target formats in the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FormatCategory {
    Image,
    Video,
    Audio,
    Document,
    Data,
    Archive,
    Encoding,
    Other,
}

impl FormatCategory {
    pub const DISPLAY_ORDER: [Self; 7] = [
        Self::Image,
        Self::Video,
        Self::Audio,
        Self::Document,
        Self::Data,
        Self::Archive,
        Self::Encoding,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Image => "Images",
            Self::Video => "Video",
            Self::Audio => "Audio",
            Self::Document => "Documents",
            Self::Data => "Data & Text",
            Self::Archive => "Archives",
            Self::Encoding => "Encoding",
            Self::Other => "Other",
        }
    }
}

/// Quality / compression preset exposed in the converter UI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QualityPreset {
    Fast,
    #[default]
    Balanced,
    High,
}

impl QualityPreset {
    pub const ALL: [Self; 3] = [Self::Fast, Self::Balanced, Self::High];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fast => "Fast",
            Self::Balanced => "Balanced",
            Self::High => "High",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ConvertOptions {
    pub quality: QualityPreset,
    pub overwrite: bool,
}

impl Default for ConvertOptions {
    fn default() -> Self {
        Self {
            quality: QualityPreset::Balanced,
            overwrite: false,
        }
    }
}

/// Cached availability of external CLI converters on this machine.
#[derive(Clone, Copy, Debug, Default)]
pub struct ToolAvailability {
    pub ffmpeg: bool,
    pub magick: bool,
    pub convert: bool,
    pub pdftoppm: bool,
    pub gs: bool,
    pub seven_zip: bool,
    pub tar: bool,
    pub zip: bool,
    pub unzip: bool,
    pub gzip: bool,
    pub zstd: bool,
    pub xz: bool,
    pub bzip2: bool,
    pub pandoc: bool,
    pub libreoffice: bool,
    pub soffice: bool,
    pub inkscape: bool,
}

impl ToolAvailability {
    pub fn detect() -> Self {
        static TOOLS: OnceLock<ToolAvailability> = OnceLock::new();
        *TOOLS.get_or_init(|| Self {
            ffmpeg: has_tool("ffmpeg"),
            magick: has_tool("magick"),
            convert: has_tool("convert"),
            pdftoppm: has_tool("pdftoppm"),
            gs: has_tool("gs"),
            seven_zip: has_tool("7z"),
            tar: has_tool("tar"),
            zip: has_tool("zip"),
            unzip: has_tool("unzip"),
            gzip: has_tool("gzip"),
            zstd: has_tool("zstd"),
            xz: has_tool("xz"),
            bzip2: has_tool("bzip2"),
            pandoc: has_tool("pandoc"),
            libreoffice: has_tool("libreoffice"),
            soffice: has_tool("soffice"),
            inkscape: has_tool("inkscape"),
        })
    }

    pub fn imagemagick_cmd(self) -> Option<&'static str> {
        if self.magick {
            Some("magick")
        } else if self.convert {
            Some("convert")
        } else {
            None
        }
    }

    pub fn office_cmd(self) -> Option<&'static str> {
        if self.libreoffice {
            Some("libreoffice")
        } else if self.soffice {
            Some("soffice")
        } else {
            None
        }
    }
}

fn has_tool(name: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return true;
        }
    }
    false
}

/// Detected format of a source file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFormat {
    pub ext: String,
    pub category: FormatCategory,
}

/// A selectable target format in the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetFormat {
    pub id: &'static str,
    pub label: &'static str,
    pub extension: &'static str,
    pub category: FormatCategory,
    pub engine: &'static str,
}

/// Detects the canonical extension and category of a file path.
pub fn detect_source_format(path: &Path) -> SourceFormat {
    let name = path
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("")
        .to_lowercase();

    for (suffix, canonical) in [
        (".tar.gz", "tar.gz"),
        (".tgz", "tar.gz"),
        (".tar.zst", "tar.zst"),
        (".tzst", "tar.zst"),
        (".tar.xz", "tar.xz"),
        (".txz", "tar.xz"),
        (".tar.bz2", "tar.bz2"),
        (".tbz2", "tar.bz2"),
    ] {
        if name.ends_with(suffix) {
            return SourceFormat {
                ext: canonical.to_string(),
                category: FormatCategory::Archive,
            };
        }
    }

    let ext = path
        .extension()
        .and_then(OsStr::to_str)
        .unwrap_or("")
        .to_lowercase();

    let category = match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "avif" | "heic" | "heif" | "gif" | "bmp" | "tif"
        | "tiff" | "ico" | "svg" | "psd" | "tga" | "ppm" | "pgm" | "pbm" | "pnm" | "jxl" => {
            FormatCategory::Image
        }
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "flv" | "wmv" | "m4v" | "ts" | "mts" | "m2ts"
        | "3gp" | "ogv" | "mpeg" | "mpg" => FormatCategory::Video,
        "mp3" | "wav" | "flac" | "ogg" | "opus" | "aac" | "m4a" | "wma" | "aiff" | "aif"
        | "alac" | "amr" | "mka" => FormatCategory::Audio,
        "pdf" | "ps" | "eps" | "md" | "markdown" | "html" | "htm" | "docx" | "doc" | "odt"
        | "rtf" | "epub" | "tex" | "rst" | "pptx" | "odp" | "xlsx" | "ods" => {
            FormatCategory::Document
        }
        "txt" | "csv" | "tsv" | "json" | "toml" | "yaml" | "yml" | "xml" | "log" | "ini" => {
            FormatCategory::Data
        }
        "zip" | "7z" | "tar" | "rar" | "gz" | "zst" | "xz" | "bz2" => FormatCategory::Archive,
        "b64" | "base64" => FormatCategory::Encoding,
        _ => FormatCategory::Other,
    };

    SourceFormat { ext, category }
}

/// Returns all compatible target formats for a single source file.
pub fn targets_for_source(source: &SourceFormat, tools: ToolAvailability) -> Vec<TargetFormat> {
    let mut out = Vec::new();
    let has_im = tools.imagemagick_cmd().is_some();
    let has_office = tools.office_cmd().is_some();

    match source.category {
        FormatCategory::Image => {
            let im_engine = if has_im { "ImageMagick" } else { "Built-in" };
            for (id, label, ext) in [
                ("png", "PNG", "png"),
                ("jpg", "JPG", "jpg"),
                ("webp", "WebP", "webp"),
                ("gif", "GIF", "gif"),
                ("bmp", "BMP", "bmp"),
                ("tiff", "TIFF", "tiff"),
                ("ico", "ICO", "ico"),
            ] {
                out.push(TargetFormat {
                    id,
                    label,
                    extension: ext,
                    category: FormatCategory::Image,
                    engine: im_engine,
                });
            }
            if has_im {
                for (id, label, ext) in [
                    ("avif", "AVIF", "avif"),
                    ("tga", "TGA", "tga"),
                    ("ppm", "PPM", "ppm"),
                ] {
                    out.push(TargetFormat {
                        id,
                        label,
                        extension: ext,
                        category: FormatCategory::Image,
                        engine: "ImageMagick",
                    });
                }
                out.push(TargetFormat {
                    id: "pdf",
                    label: "PDF",
                    extension: "pdf",
                    category: FormatCategory::Document,
                    engine: "ImageMagick",
                });
            }
        }
        FormatCategory::Video => {
            if tools.ffmpeg {
                for (id, label, ext) in [
                    ("mp4", "MP4", "mp4"),
                    ("mkv", "MKV", "mkv"),
                    ("webm", "WebM", "webm"),
                    ("mov", "MOV", "mov"),
                    ("avi", "AVI", "avi"),
                    ("gif", "GIF", "gif"),
                    ("webp", "WebP", "webp"),
                ] {
                    out.push(TargetFormat {
                        id,
                        label,
                        extension: ext,
                        category: FormatCategory::Video,
                        engine: "FFmpeg",
                    });
                }
                for (id, label, ext) in [
                    ("mp3", "MP3", "mp3"),
                    ("wav", "WAV", "wav"),
                    ("flac", "FLAC", "flac"),
                    ("ogg", "OGG", "ogg"),
                    ("opus", "Opus", "opus"),
                    ("aac", "AAC", "aac"),
                    ("m4a", "M4A", "m4a"),
                ] {
                    out.push(TargetFormat {
                        id,
                        label,
                        extension: ext,
                        category: FormatCategory::Audio,
                        engine: "FFmpeg",
                    });
                }
                for (id, label, ext) in [("png", "PNG Frame", "png"), ("jpg", "JPG Frame", "jpg")] {
                    out.push(TargetFormat {
                        id,
                        label,
                        extension: ext,
                        category: FormatCategory::Image,
                        engine: "FFmpeg",
                    });
                }
            }
        }
        FormatCategory::Audio => {
            if tools.ffmpeg {
                for (id, label, ext) in [
                    ("mp3", "MP3", "mp3"),
                    ("wav", "WAV", "wav"),
                    ("flac", "FLAC", "flac"),
                    ("ogg", "OGG", "ogg"),
                    ("opus", "Opus", "opus"),
                    ("aac", "AAC", "aac"),
                    ("m4a", "M4A", "m4a"),
                    ("aiff", "AIFF", "aiff"),
                ] {
                    out.push(TargetFormat {
                        id,
                        label,
                        extension: ext,
                        category: FormatCategory::Audio,
                        engine: "FFmpeg",
                    });
                }
            }
        }
        FormatCategory::Document => {
            if source.ext == "pdf" {
                if tools.pdftoppm || has_im {
                    let eng = if tools.pdftoppm {
                        "pdftoppm"
                    } else {
                        "ImageMagick"
                    };
                    for (id, label, ext) in [
                        ("png", "PNG", "png"),
                        ("jpg", "JPG", "jpg"),
                        ("webp", "WebP", "webp"),
                    ] {
                        out.push(TargetFormat {
                            id,
                            label,
                            extension: ext,
                            category: FormatCategory::Image,
                            engine: if id == "webp" && has_im {
                                "ImageMagick"
                            } else {
                                eng
                            },
                        });
                    }
                }
                if tools.gs {
                    out.push(TargetFormat {
                        id: "pdf",
                        label: "PDF (Optimize)",
                        extension: "pdf",
                        category: FormatCategory::Document,
                        engine: "Ghostscript",
                    });
                    out.push(TargetFormat {
                        id: "ps",
                        label: "PostScript",
                        extension: "ps",
                        category: FormatCategory::Document,
                        engine: "Ghostscript",
                    });
                }
            } else if matches!(source.ext.as_str(), "ps" | "eps") && tools.gs {
                out.push(TargetFormat {
                    id: "pdf",
                    label: "PDF",
                    extension: "pdf",
                    category: FormatCategory::Document,
                    engine: "Ghostscript",
                });
            }

            if matches!(source.ext.as_str(), "md" | "markdown" | "html" | "htm") {
                out.push(TargetFormat {
                    id: "html",
                    label: "HTML",
                    extension: "html",
                    category: FormatCategory::Document,
                    engine: if tools.pandoc { "Pandoc" } else { "Built-in" },
                });
                out.push(TargetFormat {
                    id: "txt",
                    label: "Plain Text",
                    extension: "txt",
                    category: FormatCategory::Data,
                    engine: if tools.pandoc { "Pandoc" } else { "Built-in" },
                });
            }

            if tools.pandoc {
                for (id, label, ext) in [
                    ("md", "Markdown", "md"),
                    ("html", "HTML", "html"),
                    ("docx", "DOCX", "docx"),
                    ("odt", "ODT", "odt"),
                    ("rtf", "RTF", "rtf"),
                    ("epub", "EPUB", "epub"),
                    ("txt", "Plain Text", "txt"),
                ] {
                    if !out.iter().any(|t| t.id == id) {
                        out.push(TargetFormat {
                            id,
                            label,
                            extension: ext,
                            category: if id == "txt" {
                                FormatCategory::Data
                            } else {
                                FormatCategory::Document
                            },
                            engine: "Pandoc",
                        });
                    }
                }
            }
            if has_office {
                for (id, label, ext) in [
                    ("pdf", "PDF", "pdf"),
                    ("docx", "DOCX", "docx"),
                    ("odt", "ODT", "odt"),
                    ("rtf", "RTF", "rtf"),
                    ("html", "HTML", "html"),
                    ("txt", "Plain Text", "txt"),
                ] {
                    if !out.iter().any(|t| t.id == id) {
                        out.push(TargetFormat {
                            id,
                            label,
                            extension: ext,
                            category: if id == "txt" {
                                FormatCategory::Data
                            } else {
                                FormatCategory::Document
                            },
                            engine: "LibreOffice",
                        });
                    }
                }
            }
        }
        FormatCategory::Data => {
            if source.ext == "csv" {
                out.push(TargetFormat {
                    id: "tsv",
                    label: "TSV",
                    extension: "tsv",
                    category: FormatCategory::Data,
                    engine: "Built-in",
                });
                out.push(TargetFormat {
                    id: "html",
                    label: "HTML Table",
                    extension: "html",
                    category: FormatCategory::Document,
                    engine: "Built-in",
                });
            } else if source.ext == "tsv" {
                out.push(TargetFormat {
                    id: "csv",
                    label: "CSV",
                    extension: "csv",
                    category: FormatCategory::Data,
                    engine: "Built-in",
                });
                out.push(TargetFormat {
                    id: "html",
                    label: "HTML Table",
                    extension: "html",
                    category: FormatCategory::Document,
                    engine: "Built-in",
                });
            }
            out.push(TargetFormat {
                id: "txt",
                label: "Plain Text",
                extension: "txt",
                category: FormatCategory::Data,
                engine: "Built-in",
            });
            out.push(TargetFormat {
                id: "html",
                label: "HTML",
                extension: "html",
                category: FormatCategory::Document,
                engine: "Built-in",
            });
            if tools.pandoc {
                out.push(TargetFormat {
                    id: "md",
                    label: "Markdown",
                    extension: "md",
                    category: FormatCategory::Document,
                    engine: "Pandoc",
                });
                out.push(TargetFormat {
                    id: "docx",
                    label: "DOCX",
                    extension: "docx",
                    category: FormatCategory::Document,
                    engine: "Pandoc",
                });
            }
        }
        FormatCategory::Archive => {
            // Archive targets are appended universally below.
        }
        FormatCategory::Encoding => {
            out.push(TargetFormat {
                id: "decode_b64",
                label: "Decode Base64",
                extension: "bin",
                category: FormatCategory::Encoding,
                engine: "Built-in",
            });
        }
        FormatCategory::Other => {}
    }

    // Universal archive targets (any file or archive can be packed/repacked).
    if tools.zip || tools.seven_zip {
        out.push(TargetFormat {
            id: "zip",
            label: "ZIP",
            extension: "zip",
            category: FormatCategory::Archive,
            engine: if tools.zip { "zip" } else { "7-Zip" },
        });
    }
    if tools.seven_zip {
        out.push(TargetFormat {
            id: "7z",
            label: "7Z",
            extension: "7z",
            category: FormatCategory::Archive,
            engine: "7-Zip",
        });
    }
    if tools.tar {
        out.push(TargetFormat {
            id: "tar",
            label: "TAR",
            extension: "tar",
            category: FormatCategory::Archive,
            engine: "tar",
        });
        if tools.gzip {
            out.push(TargetFormat {
                id: "tar.gz",
                label: "TAR.GZ",
                extension: "tar.gz",
                category: FormatCategory::Archive,
                engine: "tar + gzip",
            });
        }
        if tools.zstd {
            out.push(TargetFormat {
                id: "tar.zst",
                label: "TAR.ZST",
                extension: "tar.zst",
                category: FormatCategory::Archive,
                engine: "tar + zstd",
            });
        }
        if tools.xz {
            out.push(TargetFormat {
                id: "tar.xz",
                label: "TAR.XZ",
                extension: "tar.xz",
                category: FormatCategory::Archive,
                engine: "tar + xz",
            });
        }
        if tools.bzip2 {
            out.push(TargetFormat {
                id: "tar.bz2",
                label: "TAR.BZ2",
                extension: "tar.bz2",
                category: FormatCategory::Archive,
                engine: "tar + bzip2",
            });
        }
    }

    // Universal Base64 encoding for any non-b64 file.
    if source.category != FormatCategory::Encoding {
        out.push(TargetFormat {
            id: "b64",
            label: "Base64",
            extension: "b64",
            category: FormatCategory::Encoding,
            engine: "Built-in",
        });
    }

    // Deduplicate by id preserving order.
    let mut seen = std::collections::HashSet::new();
    out.retain(|t| seen.insert(t.id));
    out
}

/// Computes the common target formats supported for all given source paths.
pub fn common_targets(paths: &[PathBuf], tools: ToolAvailability) -> Vec<TargetFormat> {
    let Some((first, rest)) = paths.split_first() else {
        return Vec::new();
    };
    let mut common = targets_for_source(&detect_source_format(first), tools);
    for path in rest {
        let next = targets_for_source(&detect_source_format(path), tools);
        common.retain(|t| next.iter().any(|candidate| candidate.id == t.id));
    }
    common
}

/// Computes a non-colliding output path in the same directory as `source`.
pub fn resolve_output_path(source: &Path, target: &TargetFormat, overwrite: bool) -> PathBuf {
    let parent = source.parent().unwrap_or_else(|| Path::new("."));
    let stem = strip_known_extensions(source);
    let base = parent.join(format!("{stem}.{}", target.extension));
    if overwrite || (!base.exists() && base != source) {
        return base;
    }
    for n in 1u32..10_000 {
        let candidate = parent.join(format!("{stem} ({n}).{}", target.extension));
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{stem}-converted.{}", target.extension))
}

fn strip_known_extensions(path: &Path) -> String {
    let name = path
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("output");
    let lower = name.to_lowercase();
    for suffix in [".tar.gz", ".tar.zst", ".tar.xz", ".tar.bz2"] {
        if lower.ends_with(suffix) && name.len() > suffix.len() {
            return name[..name.len() - suffix.len()].to_string();
        }
    }
    path.file_stem()
        .and_then(OsStr::to_str)
        .unwrap_or("output")
        .to_string()
}

/// Converts `source` to `target`, returning the created output path on success.
pub fn convert_file(
    source: &Path,
    target: TargetFormat,
    options: ConvertOptions,
    tools: ToolAvailability,
) -> Result<PathBuf, String> {
    let src_fmt = detect_source_format(source);
    let dest = resolve_output_path(source, &target, options.overwrite);

    // Base64 encode / decode
    if target.id == "b64" {
        let bytes = fs::read(source).map_err(|e| format!("Read failed: {e}"))?;
        let encoded = encode_base64(&bytes);
        fs::write(&dest, encoded).map_err(|e| format!("Write failed: {e}"))?;
        return Ok(dest);
    }
    if target.id == "decode_b64" {
        let text = fs::read_to_string(source).map_err(|e| format!("Read failed: {e}"))?;
        let decoded = decode_base64(&text)?;
        fs::write(&dest, decoded).map_err(|e| format!("Write failed: {e}"))?;
        return Ok(dest);
    }

    // Archive targets (archive→archive repack or any file→archive)
    if target.category == FormatCategory::Archive {
        return convert_to_archive(source, &src_fmt, &dest, target.id, options, tools);
    }

    match src_fmt.category {
        FormatCategory::Image => convert_image(source, &dest, target.id, options, tools),
        FormatCategory::Video | FormatCategory::Audio => {
            convert_media(source, &dest, target, options, tools)
        }
        FormatCategory::Document => {
            convert_document(source, &src_fmt, &dest, target, options, tools)
        }
        FormatCategory::Data => convert_data(source, &src_fmt, &dest, target, tools),
        _ => Err(format!(
            "No conversion path from .{} to {}",
            src_fmt.ext, target.label
        )),
    }
}

fn convert_image(
    source: &Path,
    dest: &Path,
    target_id: &str,
    options: ConvertOptions,
    tools: ToolAvailability,
) -> Result<PathBuf, String> {
    if let Some(cmd_name) = tools.imagemagick_cmd() {
        let quality = match options.quality {
            QualityPreset::Fast => "70",
            QualityPreset::Balanced => "85",
            QualityPreset::High => "95",
        };
        let mut cmd = Command::new(cmd_name);
        cmd.arg(source);
        if matches!(target_id, "jpg" | "webp" | "avif") {
            cmd.arg("-quality").arg(quality);
        }
        if target_id == "ico" {
            cmd.args(["-resize", "256x256>"]);
        }
        cmd.arg(dest);
        run_cmd(&mut cmd, cmd_name)?;
        return Ok(dest.to_path_buf());
    }

    // Built-in `image` crate fallback
    let img = image::open(source).map_err(|e| format!("Image decode failed: {e}"))?;
    let format = match target_id {
        "png" => image::ImageFormat::Png,
        "jpg" => image::ImageFormat::Jpeg,
        "webp" => image::ImageFormat::WebP,
        "gif" => image::ImageFormat::Gif,
        "bmp" => image::ImageFormat::Bmp,
        "tiff" => image::ImageFormat::Tiff,
        "ico" => image::ImageFormat::Ico,
        _ => return Err(format!("ImageMagick is required for {target_id}")),
    };
    img.save_with_format(dest, format)
        .map_err(|e| format!("Image encode failed: {e}"))?;
    Ok(dest.to_path_buf())
}

fn convert_media(
    source: &Path,
    dest: &Path,
    target: TargetFormat,
    options: ConvertOptions,
    tools: ToolAvailability,
) -> Result<PathBuf, String> {
    if !tools.ffmpeg {
        return Err("FFmpeg is not installed".to_string());
    }
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(source);

    match target.category {
        FormatCategory::Video => match target.id {
            "gif" => {
                let fps = match options.quality {
                    QualityPreset::Fast => "10",
                    QualityPreset::Balanced => "15",
                    QualityPreset::High => "24",
                };
                cmd.args(["-vf", &format!("fps={fps},scale=640:-1:flags=lanczos")]);
            }
            "webp" => {
                let q = match options.quality {
                    QualityPreset::Fast => "60",
                    QualityPreset::Balanced => "75",
                    QualityPreset::High => "90",
                };
                cmd.args(["-vcodec", "libwebp", "-loop", "0", "-q:v", q]);
            }
            "webm" => {
                let crf = match options.quality {
                    QualityPreset::Fast => "36",
                    QualityPreset::Balanced => "30",
                    QualityPreset::High => "24",
                };
                cmd.args(["-c:v", "libvpx-vp9", "-crf", crf, "-b:v", "0"]);
            }
            _ => {
                let (preset, crf) = match options.quality {
                    QualityPreset::Fast => ("veryfast", "26"),
                    QualityPreset::Balanced => ("medium", "22"),
                    QualityPreset::High => ("slow", "18"),
                };
                cmd.args(["-preset", preset, "-crf", crf]);
            }
        },
        FormatCategory::Audio => {
            cmd.arg("-vn");
            let bitrate = match options.quality {
                QualityPreset::Fast => "128k",
                QualityPreset::Balanced => "192k",
                QualityPreset::High => "320k",
            };
            if !matches!(target.id, "wav" | "flac" | "aiff") {
                cmd.args(["-b:a", bitrate]);
            }
        }
        FormatCategory::Image => {
            cmd.args(["-frames:v", "1"]);
        }
        _ => {}
    }

    cmd.arg(dest);
    run_cmd(&mut cmd, "ffmpeg")?;
    Ok(dest.to_path_buf())
}

fn convert_document(
    source: &Path,
    src_fmt: &SourceFormat,
    dest: &Path,
    target: TargetFormat,
    options: ConvertOptions,
    tools: ToolAvailability,
) -> Result<PathBuf, String> {
    // PDF → image
    if src_fmt.ext == "pdf" && target.category == FormatCategory::Image {
        if tools.pdftoppm && matches!(target.id, "png" | "jpg") {
            let dpi = match options.quality {
                QualityPreset::Fast => "100",
                QualityPreset::Balanced => "150",
                QualityPreset::High => "300",
            };
            let flag = if target.id == "png" { "-png" } else { "-jpeg" };
            let prefix = dest.with_extension("");
            let mut cmd = Command::new("pdftoppm");
            cmd.args([flag, "-r", dpi, "-singlefile"])
                .arg(source)
                .arg(&prefix);
            run_cmd(&mut cmd, "pdftoppm")?;
            return Ok(dest.to_path_buf());
        }
        if let Some(im) = tools.imagemagick_cmd() {
            let dpi = match options.quality {
                QualityPreset::Fast => "100",
                QualityPreset::Balanced => "150",
                QualityPreset::High => "300",
            };
            let mut cmd = Command::new(im);
            cmd.args(["-density", dpi])
                .arg(format!("{}[0]", source.display()))
                .arg(dest);
            run_cmd(&mut cmd, im)?;
            return Ok(dest.to_path_buf());
        }
    }

    // Ghostscript for PDF optimization / PS ↔ PDF
    if tools.gs
        && ((src_fmt.ext == "pdf" && matches!(target.id, "pdf" | "ps"))
            || (matches!(src_fmt.ext.as_str(), "ps" | "eps") && target.id == "pdf"))
    {
        let device = if target.id == "ps" {
            "ps2write"
        } else {
            "pdfwrite"
        };
        let setting = match options.quality {
            QualityPreset::Fast => "/screen",
            QualityPreset::Balanced => "/ebook",
            QualityPreset::High => "/prepress",
        };
        let mut cmd = Command::new("gs");
        cmd.args([
            "-dBATCH",
            "-dNOPAUSE",
            "-q",
            &format!("-sDEVICE={device}"),
            &format!("-dPDFSETTINGS={setting}"),
            &format!("-sOutputFile={}", dest.display()),
        ])
        .arg(source);
        run_cmd(&mut cmd, "gs")?;
        return Ok(dest.to_path_buf());
    }

    // Pandoc
    if tools.pandoc {
        let mut cmd = Command::new("pandoc");
        cmd.arg(source).arg("-o").arg(dest);
        if run_cmd(&mut cmd, "pandoc").is_ok() {
            return Ok(dest.to_path_buf());
        }
    }

    // LibreOffice
    if let Some(office) = tools.office_cmd() {
        let out_dir = dest.parent().unwrap_or_else(|| Path::new("."));
        let mut cmd = Command::new(office);
        cmd.args(["--headless", "--convert-to", target.extension, "--outdir"])
            .arg(out_dir)
            .arg(source);
        run_cmd(&mut cmd, office)?;
        return Ok(dest.to_path_buf());
    }

    // Built-in MD/HTML/TXT fallback
    if matches!(src_fmt.ext.as_str(), "md" | "markdown" | "html" | "htm") {
        let content = fs::read_to_string(source).map_err(|e| format!("Read failed: {e}"))?;
        let rendered = match target.id {
            "html" => wrap_html_pre(&content),
            "txt" => strip_html_tags(&content),
            _ => return Err(format!("Install pandoc or libreoffice for {}", target.label)),
        };
        fs::write(dest, rendered).map_err(|e| format!("Write failed: {e}"))?;
        return Ok(dest.to_path_buf());
    }

    Err(format!("No converter available for {} → {}", src_fmt.ext, target.label))
}

fn convert_data(
    source: &Path,
    src_fmt: &SourceFormat,
    dest: &Path,
    target: TargetFormat,
    tools: ToolAvailability,
) -> Result<PathBuf, String> {
    let content = fs::read_to_string(source).map_err(|e| format!("Read failed: {e}"))?;
    match (src_fmt.ext.as_str(), target.id) {
        ("csv", "tsv") => {
            let out: String = content
                .lines()
                .map(|line| line.replace(',', "\t"))
                .collect::<Vec<_>>()
                .join("\n");
            fs::write(dest, out).map_err(|e| format!("Write failed: {e}"))?;
            Ok(dest.to_path_buf())
        }
        ("tsv", "csv") => {
            let out: String = content
                .lines()
                .map(|line| line.replace('\t', ","))
                .collect::<Vec<_>>()
                .join("\n");
            fs::write(dest, out).map_err(|e| format!("Write failed: {e}"))?;
            Ok(dest.to_path_buf())
        }
        ("csv", "html") => {
            fs::write(dest, delimited_to_html_table(&content, ','))
                .map_err(|e| format!("Write failed: {e}"))?;
            Ok(dest.to_path_buf())
        }
        ("tsv", "html") => {
            fs::write(dest, delimited_to_html_table(&content, '\t'))
                .map_err(|e| format!("Write failed: {e}"))?;
            Ok(dest.to_path_buf())
        }
        (_, "html") => {
            fs::write(dest, wrap_html_pre(&content)).map_err(|e| format!("Write failed: {e}"))?;
            Ok(dest.to_path_buf())
        }
        (_, "txt") => {
            fs::write(dest, content).map_err(|e| format!("Write failed: {e}"))?;
            Ok(dest.to_path_buf())
        }
        _ if tools.pandoc => {
            let mut cmd = Command::new("pandoc");
            cmd.arg(source).arg("-o").arg(dest);
            run_cmd(&mut cmd, "pandoc")?;
            Ok(dest.to_path_buf())
        }
        _ => Err(format!("Unsupported conversion: {} → {}", src_fmt.ext, target.label)),
    }
}

fn convert_to_archive(
    source: &Path,
    src_fmt: &SourceFormat,
    dest: &Path,
    target_id: &str,
    options: ConvertOptions,
    tools: ToolAvailability,
) -> Result<PathBuf, String> {
    // If source is already an archive, extract into a temp directory and repack.
    let temp_dir = if src_fmt.category == FormatCategory::Archive {
        let dir = tempfile::tempdir().map_err(|e| format!("Temp dir failed: {e}"))?;
        extract_archive_to(source, dir.path(), tools)?;
        Some(dir)
    } else {
        None
    };

    let (work_dir, item_name): (&Path, String) = if let Some(ref dir) = temp_dir {
        (dir.path(), ".".to_string())
    } else {
        let parent = source.parent().unwrap_or_else(|| Path::new("."));
        let name = source
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(|| "Invalid file name".to_string())?
            .to_string();
        (parent, name)
    };

    let level = match options.quality {
        QualityPreset::Fast => "1",
        QualityPreset::Balanced => "6",
        QualityPreset::High => "9",
    };

    match target_id {
        "zip" => {
            if tools.zip {
                let mut cmd = Command::new("zip");
                cmd.current_dir(work_dir)
                    .args(["-r", &format!("-{level}")])
                    .arg(dest)
                    .arg(&item_name);
                run_cmd(&mut cmd, "zip")?;
            } else if tools.seven_zip {
                let mut cmd = Command::new("7z");
                cmd.current_dir(work_dir)
                    .args(["a", "-tzip", &format!("-mx={level}")])
                    .arg(dest)
                    .arg(&item_name);
                run_cmd(&mut cmd, "7z")?;
            } else {
                return Err("Neither zip nor 7z is installed".to_string());
            }
        }
        "7z" => {
            let mut cmd = Command::new("7z");
            cmd.current_dir(work_dir)
                .args(["a", "-t7z", &format!("-mx={level}")])
                .arg(dest)
                .arg(&item_name);
            run_cmd(&mut cmd, "7z")?;
        }
        "tar" => {
            let mut cmd = Command::new("tar");
            cmd.current_dir(work_dir)
                .args(["-cf"])
                .arg(dest)
                .arg(&item_name);
            run_cmd(&mut cmd, "tar")?;
        }
        "tar.gz" => {
            let mut cmd = Command::new("tar");
            cmd.current_dir(work_dir)
                .args(["-czf"])
                .arg(dest)
                .arg(&item_name);
            run_cmd(&mut cmd, "tar")?;
        }
        "tar.zst" => {
            let mut cmd = Command::new("tar");
            cmd.current_dir(work_dir)
                .args(["--zstd", "-cf"])
                .arg(dest)
                .arg(&item_name);
            run_cmd(&mut cmd, "tar")?;
        }
        "tar.xz" => {
            let mut cmd = Command::new("tar");
            cmd.current_dir(work_dir)
                .args(["-cJf"])
                .arg(dest)
                .arg(&item_name);
            run_cmd(&mut cmd, "tar")?;
        }
        "tar.bz2" => {
            let mut cmd = Command::new("tar");
            cmd.current_dir(work_dir)
                .args(["-cjf"])
                .arg(dest)
                .arg(&item_name);
            run_cmd(&mut cmd, "tar")?;
        }
        _ => return Err(format!("Unsupported archive format: {target_id}")),
    }

    Ok(dest.to_path_buf())
}

fn extract_archive_to(source: &Path, dest_dir: &Path, tools: ToolAvailability) -> Result<(), String> {
    if tools.seven_zip {
        let mut cmd = Command::new("7z");
        cmd.args(["x", "-y", &format!("-o{}", dest_dir.display())])
            .arg(source);
        if run_cmd(&mut cmd, "7z").is_ok() {
            return Ok(());
        }
    }
    if tools.tar {
        let mut cmd = Command::new("tar");
        cmd.args(["-xf"]).arg(source).arg("-C").arg(dest_dir);
        if run_cmd(&mut cmd, "tar").is_ok() {
            return Ok(());
        }
    }
    if tools.unzip {
        let mut cmd = Command::new("unzip");
        cmd.args(["-o"]).arg(source).arg("-d").arg(dest_dir);
        if run_cmd(&mut cmd, "unzip").is_ok() {
            return Ok(());
        }
    }
    Err("Failed to extract source archive".to_string())
}

fn run_cmd(cmd: &mut Command, name: &str) -> Result<(), String> {
    let output = cmd
        .output()
        .map_err(|e| format!("Failed to launch {name}: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.lines().last().unwrap_or("unknown error").trim();
        Err(format!("{name} failed: {detail}"))
    }
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn wrap_html_pre(text: &str) -> String {
    format!(
        "<!doctype html>\n<html><head><meta charset=\"utf-8\"></head><body><pre>{}</pre></body></html>\n",
        escape_html(text)
    )
}

fn strip_html_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn delimited_to_html_table(text: &str, sep: char) -> String {
    let mut out = String::from(
        "<!doctype html>\n<html><head><meta charset=\"utf-8\"><style>table{border-collapse:collapse}td,th{border:1px solid #ccc;padding:4px 8px}</style></head><body><table>\n",
    );
    for (idx, line) in text.lines().enumerate() {
        let tag = if idx == 0 { "th" } else { "td" };
        out.push_str("<tr>");
        for cell in line.split(sep) {
            out.push('<');
            out.push_str(tag);
            out.push('>');
            out.push_str(&escape_html(cell.trim()));
            out.push_str("</");
            out.push_str(tag);
            out.push('>');
        }
        out.push_str("</tr>\n");
    }
    out.push_str("</table></body></html>\n");
    out
}

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn encode_base64(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(B64_TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64_TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let mut vals = Vec::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            vals.push(255u8);
            continue;
        }
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err("Invalid Base64 character".to_string()),
        };
        vals.push(val);
    }
    if vals.len() % 4 != 0 {
        return Err("Invalid Base64 length".to_string());
    }
    let mut out = Vec::with_capacity(vals.len() / 4 * 3);
    for chunk in vals.chunks_exact(4) {
        let a = chunk[0] as u32;
        let b = chunk[1] as u32;
        let c = if chunk[2] == 255 { 0 } else { chunk[2] as u32 };
        let d = if chunk[3] == 255 { 0 } else { chunk[3] as u32 };
        let triple = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((triple >> 16) & 0xff) as u8);
        if chunk[2] != 255 {
            out.push(((triple >> 8) & 0xff) as u8);
        }
        if chunk[3] != 255 {
            out.push((triple & 0xff) as u8);
        }
    }
    Ok(out)
}
