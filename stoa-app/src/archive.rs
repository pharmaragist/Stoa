//! Archive detection, listing, and extraction via system tools.
//! All operations may block and must be called on the background executor.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const ARCHIVE_MIMES: &[&str] = &[
    "application/zip",
    "application/x-tar",
    "application/x-compressed-tar",
    "application/x-bzip-compressed-tar",
    "application/x-xz-compressed-tar",
    "application/x-zstd-compressed-tar",
    "application/gzip",
    "application/x-gzip",
    "application/x-bzip2",
    "application/x-xz",
    "application/zstd",
    "application/x-lz4",
    "application/x-lzip",
    "application/x-7z-compressed",
    "application/x-rar",
    "application/vnd.rar",
    "application/x-cd-image",
    "application/vnd.ms-cab-compressed",
    "application/x-archive",
    "application/vnd.debian.binary-package",
    "application/x-rpm",
    "application/x-cpio",
    "application/java-archive",
    "application/vnd.comicbook+zip",
    "application/vnd.comicbook-rar",
];

const COMPOUND_TAR_EXTS: &[&str] = &[
    ".tar.gz",
    ".tar.bz2",
    ".tar.bz",
    ".tar.xz",
    ".tar.zst",
    ".tar.zstd",
    ".tar.lz",
    ".tar.lz4",
    ".tar.lzo",
    ".tar.Z",
];

const ARCHIVE_EXTS: &[&str] = &[
    "zip", "tar", "tgz", "tbz", "tbz2", "txz", "tzst", "tlz", "gz", "bz2", "xz", "zst", "zstd",
    "lz4", "lz", "7z", "rar", "iso", "cab", "ar", "deb", "rpm", "cpio", "jar", "war", "apk",
    "epub", "cbz", "cbr",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArchiveKind {
    Tar,
    Zip,
    Rar,
    SingleStream(&'static str),
    Generic,
}

fn lower_name(path: &Path) -> String {
    path.file_name()
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

fn lower_ext(path: &Path) -> Option<String> {
    path.extension()
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase)
}

fn classify(path: &Path) -> ArchiveKind {
    let name = lower_name(path);
    if COMPOUND_TAR_EXTS.iter().any(|ext| name.ends_with(ext)) {
        return ArchiveKind::Tar;
    }
    match lower_ext(path).as_deref() {
        Some("tar" | "tgz" | "tbz" | "tbz2" | "txz" | "tzst" | "tlz") => ArchiveKind::Tar,
        Some("zip" | "jar" | "war" | "apk" | "epub" | "cbz") => ArchiveKind::Zip,
        Some("rar" | "cbr") => ArchiveKind::Rar,
        Some("gz") => ArchiveKind::SingleStream("gzip"),
        Some("bz2") => ArchiveKind::SingleStream("bzip2"),
        Some("xz") => ArchiveKind::SingleStream("xz"),
        Some("zst" | "zstd") => ArchiveKind::SingleStream("zstd"),
        _ => ArchiveKind::Generic,
    }
}

pub fn is_archive(path: &Path) -> bool {
    let name = lower_name(path);
    if COMPOUND_TAR_EXTS.iter().any(|ext| name.ends_with(ext)) {
        return true;
    }
    if lower_ext(path)
        .as_deref()
        .is_some_and(|ext| ARCHIVE_EXTS.contains(&ext))
    {
        return true;
    }
    let mime = crate::display::mime_essence(path);
    ARCHIVE_MIMES.contains(&mime.as_str())
}

/// Default folder name for extraction, stripping compound `.tar.*` extensions.
pub fn archive_stem(path: &Path) -> String {
    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "extracted".to_owned());
    let lower = file_name.to_ascii_lowercase();
    for ext in COMPOUND_TAR_EXTS {
        if lower.ends_with(ext) && file_name.len() > ext.len() {
            return file_name[..file_name.len() - ext.len()].to_owned();
        }
    }
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "extracted".to_owned())
}

pub fn default_extract_destination(archive: &Path) -> PathBuf {
    let parent = archive.parent().unwrap_or_else(|| Path::new("."));
    parent.join(archive_stem(archive))
}

pub fn expand_destination(raw: &str, archive: &Path) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return Some(home.join(rest));
    }
    if trimmed == "~"
        && let Some(home) = dirs::home_dir()
    {
        return Some(home);
    }
    let path = PathBuf::from(trimmed);
    if path.is_absolute() {
        Some(path)
    } else {
        let parent = archive.parent().unwrap_or_else(|| Path::new("."));
        Some(parent.join(path))
    }
}

fn run_tool(program: &str, args: &[&OsStr]) -> Option<Result<Output, String>> {
    match Command::new(program).args(args).output() {
        Ok(output) => {
            if output.status.success() {
                Some(Ok(output))
            } else {
                let err = String::from_utf8_lossy(&output.stderr).trim().to_owned();
                let out = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                let msg = if !err.is_empty() { err } else { out };
                Some(Err(if msg.is_empty() {
                    format!("{program} exited with status {}", output.status)
                } else {
                    msg
                }))
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => Some(Err(format!("{program}: {err}"))),
    }
}

fn parse_lines(output: Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

fn parse_7z_slt(output: Output) -> Vec<String> {
    let text = String::from_utf8_lossy(&output.stdout);
    let mut in_entries = false;
    let mut entries = Vec::new();
    for line in text.lines() {
        if line == "----------" {
            in_entries = true;
            continue;
        }
        if in_entries && let Some(path) = line.strip_prefix("Path = ") {
            if !path.is_empty() {
                entries.push(path.to_owned());
            }
        }
    }
    entries
}

fn list_with_7z(archive: &Path) -> Option<Result<Vec<String>, String>> {
    let archive_arg = archive.as_os_str();
    for bin in ["7z", "7zz", "7za"] {
        if let Some(res) = run_tool(bin, &[OsStr::new("l"), OsStr::new("-slt"), archive_arg]) {
            return Some(res.map(parse_7z_slt));
        }
    }
    None
}

fn extract_with_7z(archive: &Path, destination: &Path) -> Option<Result<(), String>> {
    let mut out_arg = std::ffi::OsString::from("-o");
    out_arg.push(destination.as_os_str());
    let archive_arg = archive.as_os_str();
    for bin in ["7z", "7zz", "7za"] {
        if let Some(res) = run_tool(
            bin,
            &[
                OsStr::new("x"),
                OsStr::new("-y"),
                out_arg.as_os_str(),
                archive_arg,
            ],
        ) {
            return Some(res.map(|_| ()));
        }
    }
    None
}

pub fn list_entries(archive: &Path) -> Result<Vec<String>, String> {
    let arg = archive.as_os_str();
    let kind = classify(archive);
    let mut last_err = None;

    let attempts: &[fn(&Path, &OsStr) -> Option<Result<Vec<String>, String>>] = match kind {
        ArchiveKind::Tar => &[
            |_, a| run_tool("tar", &[OsStr::new("-tf"), a]).map(|r| r.map(parse_lines)),
            |_, a| run_tool("bsdtar", &[OsStr::new("-tf"), a]).map(|r| r.map(parse_lines)),
            |p, _| list_with_7z(p),
        ],
        ArchiveKind::Zip => &[
            |_, a| run_tool("unzip", &[OsStr::new("-Z1"), a]).map(|r| r.map(parse_lines)),
            |p, _| list_with_7z(p),
            |_, a| run_tool("bsdtar", &[OsStr::new("-tf"), a]).map(|r| r.map(parse_lines)),
        ],
        ArchiveKind::Rar => &[
            |_, a| run_tool("unrar", &[OsStr::new("lb"), a]).map(|r| r.map(parse_lines)),
            |p, _| list_with_7z(p),
            |_, a| run_tool("bsdtar", &[OsStr::new("-tf"), a]).map(|r| r.map(parse_lines)),
        ],
        ArchiveKind::SingleStream(_) => {
            return Ok(vec![archive_stem(archive)]);
        }
        ArchiveKind::Generic => &[
            |p, _| list_with_7z(p),
            |_, a| run_tool("bsdtar", &[OsStr::new("-tf"), a]).map(|r| r.map(parse_lines)),
            |_, a| run_tool("tar", &[OsStr::new("-tf"), a]).map(|r| r.map(parse_lines)),
        ],
    };

    for attempt in attempts {
        if let Some(result) = attempt(archive, arg) {
            match result {
                Ok(items) => return Ok(items),
                Err(err) => last_err = Some(err),
            }
        }
    }

    Err(last_err.unwrap_or_else(|| "No supported archive tool found".to_owned()))
}

pub fn extract_to(archive: &Path, destination: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(destination)
        .map_err(|err| format!("Cannot create destination directory: {err}"))?;
    let arg = archive.as_os_str();
    let dest = destination.as_os_str();
    let kind = classify(archive);
    let mut last_err = None;

    if let ArchiveKind::SingleStream(tool) = kind {
        let target = destination.join(archive_stem(archive));
        let file = File::create(&target)
            .map_err(|err| format!("Cannot create output file: {err}"))?;
        let status = Command::new(tool)
            .arg("-dc")
            .arg(archive)
            .stdout(file)
            .status();
        match status {
            Ok(s) if s.success() => return Ok(destination.to_path_buf()),
            Ok(s) => last_err = Some(format!("{tool} exited with status {s}")),
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                last_err = Some(format!("{tool}: {err}"))
            }
            Err(_) => {}
        }
        if let Some(Ok(())) = extract_with_7z(archive, destination) {
            return Ok(destination.to_path_buf());
        }
        return Err(last_err.unwrap_or_else(|| format!("No tool found to decompress {tool}")));
    }

    let attempts: &[fn(&Path, &Path, &OsStr, &OsStr) -> Option<Result<(), String>>] = match kind {
        ArchiveKind::Tar => &[
            |_, _, a, d| {
                run_tool("tar", &[OsStr::new("-xf"), a, OsStr::new("-C"), d]).map(|r| r.map(|_| ()))
            },
            |_, _, a, d| {
                run_tool("bsdtar", &[OsStr::new("-xf"), a, OsStr::new("-C"), d])
                    .map(|r| r.map(|_| ()))
            },
            |p, d, _, _| extract_with_7z(p, d),
        ],
        ArchiveKind::Zip => &[
            |_, _, a, d| {
                run_tool("unzip", &[OsStr::new("-oq"), a, OsStr::new("-d"), d])
                    .map(|r| r.map(|_| ()))
            },
            |p, d, _, _| extract_with_7z(p, d),
            |_, _, a, d| {
                run_tool("bsdtar", &[OsStr::new("-xf"), a, OsStr::new("-C"), d])
                    .map(|r| r.map(|_| ()))
            },
        ],
        ArchiveKind::Rar => &[
            |_, _, a, d| {
                run_tool("unrar", &[OsStr::new("x"), OsStr::new("-o+"), OsStr::new("-y"), a, d])
                    .map(|r| r.map(|_| ()))
            },
            |p, d, _, _| extract_with_7z(p, d),
            |_, _, a, d| {
                run_tool("bsdtar", &[OsStr::new("-xf"), a, OsStr::new("-C"), d])
                    .map(|r| r.map(|_| ()))
            },
        ],
        ArchiveKind::Generic | ArchiveKind::SingleStream(_) => &[
            |p, d, _, _| extract_with_7z(p, d),
            |_, _, a, d| {
                run_tool("bsdtar", &[OsStr::new("-xf"), a, OsStr::new("-C"), d])
                    .map(|r| r.map(|_| ()))
            },
            |_, _, a, d| {
                run_tool("tar", &[OsStr::new("-xf"), a, OsStr::new("-C"), d]).map(|r| r.map(|_| ()))
            },
        ],
    };

    for attempt in attempts {
        if let Some(result) = attempt(archive, destination, arg, dest) {
            match result {
                Ok(()) => return Ok(destination.to_path_buf()),
                Err(err) => last_err = Some(err),
            }
        }
    }

    Err(last_err.unwrap_or_else(|| "No supported archive tool found".to_owned()))
}
