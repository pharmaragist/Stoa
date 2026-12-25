//! Off-main-thread helpers for Preview panel QoL tools:
//! - File checksums (BLAKE3, MD5, SHA-256) & verification
//! - Quick image transforms (rotate CW/CCW, flip H/V, strip EXIF)
//! - Multi-page PDF rendering via `pdfinfo` + `pdftoppm`

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use gpui::RenderImage;
use image::Frame;
use md5::Digest as _;

#[derive(Clone, Debug)]
pub struct FileChecksums {
    pub blake3: String,
    pub md5: String,
    pub sha256: Option<String>,
}

impl FileChecksums {
    /// Checks if `expected` (trimmed, case-insensitive) matches any computed digest.
    pub fn verify(&self, expected: &str) -> Option<&'static str> {
        let needle = expected.trim().to_lowercase();
        if needle.is_empty() {
            return None;
        }
        if self.blake3 == needle {
            return Some("BLAKE3");
        }
        if self.md5 == needle {
            return Some("MD5");
        }
        if self.sha256.as_deref() == Some(needle.as_str()) {
            return Some("SHA-256");
        }
        None
    }
}

/// Computes BLAKE3, MD5, and (when `sha256sum` is available) SHA-256 for `path`.
pub fn compute_checksums(path: &Path) -> Result<FileChecksums, String> {
    let file = File::open(path).map_err(|e| format!("Cannot open file: {e}"))?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut b3 = blake3::Hasher::new();
    let mut md5_hasher = md5::Md5::new();
    let mut buf = [0u8; 64 * 1024];

    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Read error: {e}"))?;
        if n == 0 {
            break;
        }
        b3.update(&buf[..n]);
        md5_hasher.update(&buf[..n]);
    }

    let blake3_hex = b3.finalize().to_hex().to_string();
    let md5_hex = format!("{:x}", md5_hasher.finalize());
    let sha256 = Command::new("sha256sum")
        .arg(path)
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| {
            String::from_utf8(out.stdout)
                .ok()
                .and_then(|s| s.split_whitespace().next().map(|h| h.to_lowercase()))
        });

    Ok(FileChecksums {
        blake3: blake3_hex,
        md5: md5_hex,
        sha256,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageToolOp {
    RotateCw,
    RotateCcw,
    FlipH,
    FlipV,
}

impl ImageToolOp {
    pub fn label(self) -> &'static str {
        match self {
            Self::RotateCw => "Rotated 90° CW",
            Self::RotateCcw => "Rotated 90° CCW",
            Self::FlipH => "Flipped horizontally",
            Self::FlipV => "Flipped vertically",
        }
    }
}

/// Applies a quick image transform in-place via a temporary file.
pub fn apply_image_op(path: &Path, op: ImageToolOp) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("png");
    let tmp = tempfile::Builder::new()
        .prefix(".stoa-img-")
        .suffix(&format!(".{ext}"))
        .tempfile_in(parent)
        .map_err(|e| format!("Temp file failed: {e}"))?;
    let tmp_path = tmp.path().to_path_buf();

    // Prefer ImageMagick when available for broad format & EXIF support.
    let magick_cmd = if Command::new("magick").arg("-version").output().is_ok() {
        Some("magick")
    } else if Command::new("convert").arg("-version").output().is_ok() {
        Some("convert")
    } else {
        None
    };

    if let Some(cmd_name) = magick_cmd {
        let mut cmd = Command::new(cmd_name);
        cmd.arg(path);
        match op {
            ImageToolOp::RotateCw => {
                cmd.args(["-rotate", "90"]);
            }
            ImageToolOp::RotateCcw => {
                cmd.args(["-rotate", "-90"]);
            }
            ImageToolOp::FlipH => {
                cmd.arg("-flop");
            }
            ImageToolOp::FlipV => {
                cmd.arg("-flip");
            }
        }
        cmd.arg(&tmp_path);
        let out = cmd
            .output()
            .map_err(|e| format!("Failed to run {cmd_name}: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!("{cmd_name} failed: {}", err.trim()));
        }
    } else {
        // Built-in `image` crate fallback.
        let img = image::open(path).map_err(|e| format!("Image open failed: {e}"))?;
        let transformed = match op {
            ImageToolOp::RotateCw => img.rotate90(),
            ImageToolOp::RotateCcw => img.rotate270(),
            ImageToolOp::FlipH => img.fliph(),
            ImageToolOp::FlipV => img.flipv(),
        };
        transformed
            .save(&tmp_path)
            .map_err(|e| format!("Image save failed: {e}"))?;
    }

    tmp.persist(path)
        .map_err(|e| format!("Failed to replace image: {e}"))?;
    Ok(())
}

/// Returns total page count of a PDF using `pdfinfo`.
pub fn pdf_page_count(path: &Path) -> Option<usize> {
    let out = Command::new("pdfinfo").arg(path).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Pages:") {
            if let Ok(n) = rest.trim().parse::<usize>() {
                return (n > 0).then_some(n);
            }
        }
    }
    None
}

/// Renders a 1-based PDF page into a `RenderImage` using `pdftoppm` at a fast,
/// crisp resolution (`dpi`, e.g. 96 for sidebar or 120 for modal).
pub fn render_pdf_page_dpi(path: &Path, page: usize, dpi: u32) -> Result<Arc<RenderImage>, String> {
    let dir = tempfile::tempdir().map_err(|e| format!("Temp dir failed: {e}"))?;
    let prefix = dir.path().join("page");
    let page_str = page.to_string();
    let dpi_str = dpi.to_string();
    let out = Command::new("pdftoppm")
        .args([
            "-png",
            "-r",
            &dpi_str,
            "-f",
            &page_str,
            "-l",
            &page_str,
            "-singlefile",
        ])
        .arg(path)
        .arg(&prefix)
        .output()
        .map_err(|e| format!("pdftoppm failed: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let png_path = dir.path().join("page.png");
    let mut rgba = image::open(&png_path)
        .map_err(|e| format!("Decode rendered PDF page failed: {e}"))?
        .into_rgba8();
    // GPUI RenderImage expects BGRA pixel order.
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let frame = Frame::new(rgba);
    Ok(Arc::new(RenderImage::new(vec![frame])))
}

/// Renders a 1-based PDF page into a `RenderImage` at fast sidebar resolution (96 DPI).
pub fn render_pdf_page(path: &Path, page: usize) -> Result<Arc<RenderImage>, String> {
    render_pdf_page_dpi(path, page, 96)
}
