use std::ffi::CString;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};

pub fn unmount_mount_point(path: &Path) -> Result<()> {
    let c_path = CString::new(path.as_os_str().as_bytes()).context("invalid mount path")?;
    if unsafe { libc::umount2(c_path.as_ptr(), 0) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().into())
    }
}

pub fn open_path(path: &Path) -> Result<()> {
    if path.extension().and_then(|ext| ext.to_str()) == Some("desktop")
        && let Ok(bytes) = std::fs::read_to_string(path)
        && let Ok(entry) =
            freedesktop_desktop_entry::DesktopEntry::from_str(path, &bytes, None::<&[&str]>)
        && let Ok(exec) = entry.parse_exec()
        && let Some((program, args)) = exec.split_first()
    {
        std::process::Command::new(program).args(args).spawn()?;
        return Ok(());
    }
    open::that(path)?;
    Ok(())
}

pub fn open_terminal(dir: &Path) -> Result<()> {
    let dir = if dir.is_dir() {
        dir
    } else {
        dir.parent().unwrap_or(dir)
    };
    let mut candidates = Vec::new();
    if let Ok(term) = std::env::var("TERMINAL") {
        let trimmed = term.trim();
        if !trimmed.is_empty() {
            candidates.push(trimmed.to_owned());
        }
    }
    if let Some(term) = stoa_app::kde::value("General", "TerminalApplication") {
        let trimmed = term.trim();
        if !trimmed.is_empty() {
            candidates.push(trimmed.to_owned());
        }
    }
    for fallback in ["konsole", "kitty", "foot", "alacritty", "ghostty", "wezterm"] {
        candidates.push(fallback.to_owned());
    }
    for program in candidates {
        let mut command = std::process::Command::new(&program);
        command.current_dir(dir);
        match command.spawn() {
            Ok(_) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        }
    }
    anyhow::bail!("No terminal emulator found")
}

pub fn open_with(desktop_entry: &Path, paths: &[PathBuf]) -> Result<()> {
    let entry = freedesktop_desktop_entry::DesktopEntry::from_path(desktop_entry, None::<&[&str]>)?;
    for args in launch_commands(&entry, paths)? {
        let (program, args) = args
            .split_first()
            .context("desktop entry has no Exec command")?;
        std::process::Command::new(program).args(args).spawn()?;
    }
    Ok(())
}

/// Builds the argv of every process to launch. Single-value field codes
/// (`%f`, `%u`) get one process per path; list codes and entries without a
/// field code receive every path in one process.
fn launch_commands(
    entry: &freedesktop_desktop_entry::DesktopEntry,
    paths: &[PathBuf],
) -> Result<Vec<Vec<String>>> {
    const FIELD_CODES: [&str; 4] = ["%f", "%F", "%u", "%U"];
    let exec = entry.exec().unwrap_or_default();
    let uris = exec.contains("%u") || exec.contains("%U");
    let single = exec.contains("%f") || exec.contains("%u");
    let value = |path: &Path| {
        if uris {
            file_uri(path)
        } else {
            path.to_string_lossy().into_owned()
        }
    };
    let groups: Vec<Vec<String>> = if single && paths.len() > 1 {
        paths.iter().map(|path| vec![value(path)]).collect()
    } else {
        vec![paths.iter().map(|path| value(path)).collect()]
    };
    groups
        .into_iter()
        .map(|values| {
            let values: Vec<&str> = values.iter().map(String::as_str).collect();
            let mut args = entry.parse_exec_with_uris(&values, &[] as &[&str])?;
            if !FIELD_CODES.iter().any(|code| exec.contains(code)) {
                args.extend(values.into_iter().map(str::to_owned));
            }
            Ok(args)
        })
        .collect()
}

pub fn file_uri(path: &Path) -> String {
    stoa_app::pathcode::file_uri(path)
}

pub fn runtime_socket_path() -> PathBuf {
    dirs::runtime_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("stoa.sock")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchMode {
    Browse,
    Pick,
    PickDirectory,
}

/// Initial launch target. `explicit_path` is false only when no path argument
/// was given and the fallback was chosen, so remembered history may replace it.
#[derive(Debug)]
pub struct Launch {
    pub path: PathBuf,
    pub mode: LaunchMode,
    pub explicit_path: bool,
}

/// Parses the initial path and picker flags. `--pick` and `--pick-dir`
/// deliberately skip the single-instance forward: a picker must own its
/// stdout so the calling process receives the chosen path.
pub fn initial_launch() -> Launch {
    #[cfg(feature = "profiler")]
    return Launch {
        path: crate::profile::startup_path(),
        mode: LaunchMode::Browse,
        explicit_path: true,
    };

    #[cfg(not(feature = "profiler"))]
    {
        let mut mode = LaunchMode::Browse;
        let mut path = None;
        for arg in std::env::args_os().skip(1) {
            match arg.to_str() {
                Some("--pick") => mode = LaunchMode::Pick,
                Some("--pick-dir") => mode = LaunchMode::PickDirectory,
                Some(flag) if flag.starts_with('-') => {}
                _ if path.is_none() => path = Some(uri_to_path(arg)),
                _ => {}
            }
        }
        let explicit_path = path.is_some();
        let path = path.unwrap_or_else(|| {
            dirs::home_dir()
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("/"))
        });
        Launch {
            path,
            mode,
            explicit_path,
        }
    }
}

fn uri_to_path(arg: std::ffi::OsString) -> PathBuf {
    let Some(text) = arg.to_str() else {
        return PathBuf::from(arg);
    };
    if text.starts_with('/') || text.starts_with("file:") {
        if let Some(path) = stoa_app::dbus::uri_to_path(text) {
            return path;
        }
    }
    PathBuf::from(arg)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenRequest {
    pub path: PathBuf,
    pub restore_paths: bool,
}

fn fallback_home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

fn parse_open_request(message: &str) -> Option<OpenRequest> {
    let payload = message.trim().strip_prefix("open\t")?;
    if payload.is_empty() {
        Some(OpenRequest {
            path: fallback_home(),
            restore_paths: true,
        })
    } else {
        Some(OpenRequest {
            path: PathBuf::from(payload),
            restore_paths: false,
        })
    }
}

/// Sends an open request to the running instance. `target = None` represents a
/// plain launch, which restores remembered navigation history in the new
/// window instead of forcing the fallback home directory.
pub fn forward_to_running(socket: &Path, target: Option<&Path>) -> bool {
    let Ok(mut stream) = UnixStream::connect(socket) else {
        return false;
    };
    let message = match target {
        Some(path) => format!("open\t{}\n", path.display()),
        None => "open\t\n".to_owned(),
    };
    let _ = stream.write_all(message.as_bytes());
    true
}

pub fn open_listener(socket: &Path) -> Result<async_channel::Receiver<OpenRequest>> {
    let _ = std::fs::remove_file(socket);
    let listener =
        UnixListener::bind(socket).with_context(|| format!("bind socket {}", socket.display()))?;
    listener.set_nonblocking(false).ok();
    let (tx, rx) = async_channel::unbounded::<OpenRequest>();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buf = String::new();
            if stream.read_to_string(&mut buf).is_ok() {
                let request = parse_open_request(&buf).unwrap_or_else(|| OpenRequest {
                    path: fallback_home(),
                    restore_paths: false,
                });
                let _ = tx.send_blocking(request);
            }
        }
    });
    Ok(rx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use freedesktop_desktop_entry::DesktopEntry;

    fn entry(exec: &str) -> DesktopEntry {
        let input = format!("[Desktop Entry]\nType=Application\nName=Test\nExec={exec}\n");
        DesktopEntry::from_str(
            "/usr/share/applications/test.desktop",
            &input,
            None::<&[&str]>,
        )
        .expect("valid desktop entry")
    }

    fn paths() -> Vec<PathBuf> {
        vec![PathBuf::from("/tmp/one.txt"), PathBuf::from("/tmp/two.txt")]
    }

    #[test]
    fn list_field_codes_receive_every_path() {
        let commands = launch_commands(&entry("viewer %F"), &paths()).unwrap();
        assert_eq!(commands, [vec!["viewer", "/tmp/one.txt", "/tmp/two.txt"]]);
    }

    #[test]
    fn url_list_field_codes_receive_file_uris() {
        let commands =
            launch_commands(&entry("viewer %U"), &[PathBuf::from("/tmp/a b.txt")]).unwrap();
        assert_eq!(commands, [vec!["viewer", "file:///tmp/a%20b.txt"]]);
    }

    #[test]
    fn single_field_codes_get_one_process_per_path() {
        let commands = launch_commands(&entry("viewer %f"), &paths()).unwrap();
        assert_eq!(
            commands,
            [
                vec!["viewer", "/tmp/one.txt"],
                vec!["viewer", "/tmp/two.txt"],
            ]
        );
    }

    #[test]
    fn entries_without_field_codes_still_receive_paths() {
        let commands = launch_commands(&entry("viewer"), &paths()).unwrap();
        assert_eq!(commands, [vec!["viewer", "/tmp/one.txt", "/tmp/two.txt"]]);
    }

    #[test]
    fn plain_forward_requests_history_restore() {
        let request = parse_open_request("open\t\n").unwrap();
        assert!(request.restore_paths);
        assert_eq!(request.path, fallback_home());
    }

    #[test]
    fn explicit_path_forward_opens_that_path() {
        let request = parse_open_request("open\t/tmp/example\n").unwrap();
        assert!(!request.restore_paths);
        assert_eq!(request.path, PathBuf::from("/tmp/example"));
    }

    #[test]
    fn malformed_forward_is_rejected() {
        assert!(parse_open_request("garbage").is_none());
    }
}
