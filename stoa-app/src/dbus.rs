//! Desktop integration over D-Bus.
//!
//! The service runs on a background thread and forwards work to the GPUI
//! foreground through an `async_channel`. Queries that need an answer (window
//! state, per-folder sort order) wait on a short-lived reply channel so the
//! foreground remains the single owner of workspace state.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::Result;
use async_channel::Sender;
use stoa_core::api::{SortDirection, SortKey};
use zbus::blocking::Connection;
use zbus::fdo::RequestNameFlags;

pub const FILE_MANAGER_NAME: &str = "org.freedesktop.FileManager1";
pub const FILE_MANAGER_PATH: &str = "/org/freedesktop/FileManager1";
pub const DOLPHIN_PATH: &str = "/dolphin/Dolphin_1";

const QUERY_TIMEOUT: Duration = Duration::from_millis(1500);

#[derive(Debug)]
pub enum DbusRequest {
    OpenDirectories(Vec<PathBuf>),
    ShowItems(Vec<PathBuf>),
    ShowItemProperties(Vec<PathBuf>),
    Trash(Vec<PathBuf>),
    ActivateWindow,
    PasteIntoFolder,
    CloseWindow,
    Query {
        query: Query,
        reply: mpsc::Sender<QueryReply>,
    },
}

#[derive(Clone, Debug)]
pub enum Query {
    IsActiveWindow,
    IsUrlOpen(PathBuf),
    IsItemVisible(PathBuf),
    SortOrder(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueryReply {
    Bool(bool),
    SortOrder { role: String, order: String },
}

impl QueryReply {
    pub fn default_for(query: &Query) -> Self {
        match query {
            Query::SortOrder(_) => Self::SortOrder {
                role: dolphin_sort_role(SortKey::Name).to_owned(),
                order: SortDirection::Ascending.as_str().to_owned(),
            },
            _ => Self::Bool(false),
        }
    }
}

/// Converts a `file:` URI (or absolute local path) into a filesystem path.
///
/// D-Bus clients send percent-encoded URIs; decode to raw bytes so non-UTF-8
/// Unix filenames survive the round trip. Remote authorities are rejected.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    if uri.is_empty() {
        return None;
    }
    if let Some(rest) = uri.strip_prefix("file://") {
        let (authority, path) = match rest.find('/') {
            Some(0) => ("", rest),
            Some(index) => (&rest[..index], &rest[index..]),
            None => (rest, "/"),
        };
        if !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost") {
            return None;
        }
        let bytes = percent_decode(path.as_bytes())?;
        return Some(PathBuf::from(OsString::from_vec(bytes)));
    }
    if let Some(rest) = uri.strip_prefix("file:") {
        if !rest.starts_with('/') {
            return None;
        }
        let bytes = percent_decode(rest.as_bytes())?;
        return Some(PathBuf::from(OsString::from_vec(bytes)));
    }
    if let Some(rest) = uri.strip_prefix('/') {
        let bytes = percent_decode(rest.as_bytes())?;
        let mut path = Vec::with_capacity(bytes.len() + 1);
        path.push(b'/');
        path.extend_from_slice(&bytes);
        return Some(PathBuf::from(OsString::from_vec(path)));
    }
    None
}

fn percent_decode(input: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len());
    let mut index = 0;
    while index < input.len() {
        if input[index] == b'%' {
            if index + 2 >= input.len() {
                return None;
            }
            let high = hex_value(input[index + 1])?;
            let low = hex_value(input[index + 2])?;
            out.push((high << 4) | low);
            index += 3;
        } else {
            out.push(input[index]);
            index += 1;
        }
    }
    Some(out)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn parse_uris(uris: &[String]) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for uri in uris {
        let Some(path) = uri_to_path(uri) else {
            continue;
        };
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

/// Dolphin's `ViewProperties` sort role names, so desktop clients that read
/// `SortOrderForUrl` understand Stoa's order.
pub fn dolphin_sort_role(key: SortKey) -> &'static str {
    match key {
        SortKey::Name => "name",
        SortKey::Size => "size",
        SortKey::Modified => "modificationtime",
        SortKey::Created => "creationtime",
        SortKey::Accessed => "accesstime",
        SortKey::Kind => "type",
    }
}

fn send(tx: &Sender<DbusRequest>, request: DbusRequest) {
    if tx.send_blocking(request).is_err() {
        tracing::debug!("D-Bus request dropped: foreground channel closed");
    }
}

fn ask(tx: &Sender<DbusRequest>, query: Query) -> Option<QueryReply> {
    let (reply_tx, reply_rx) = mpsc::channel();
    send(
        tx,
        DbusRequest::Query {
            query,
            reply: reply_tx,
        },
    );
    reply_rx.recv_timeout(QUERY_TIMEOUT).ok()
}

struct FileManagerInterface {
    tx: Sender<DbusRequest>,
}

#[zbus::interface(name = "org.freedesktop.FileManager1")]
impl FileManagerInterface {
    #[zbus(name = "ShowFolders")]
    fn show_folders(&self, uris: Vec<String>, _startup_id: String) {
        let paths = parse_uris(&uris);
        if !paths.is_empty() {
            send(&self.tx, DbusRequest::OpenDirectories(paths));
        }
    }

    #[zbus(name = "ShowItems")]
    fn show_items(&self, uris: Vec<String>, _startup_id: String) {
        let paths = parse_uris(&uris);
        if !paths.is_empty() {
            send(&self.tx, DbusRequest::ShowItems(paths));
        }
    }

    #[zbus(name = "ShowItemProperties")]
    fn show_item_properties(&self, uris: Vec<String>, _startup_id: String) {
        let paths = parse_uris(&uris);
        if !paths.is_empty() {
            send(&self.tx, DbusRequest::ShowItemProperties(paths));
        }
    }

    #[zbus(name = "Trash")]
    fn trash(&self, uris: Vec<String>) {
        let paths = parse_uris(&uris);
        if !paths.is_empty() {
            send(&self.tx, DbusRequest::Trash(paths));
        }
    }

    #[zbus(name = "SortOrderForUrl", out_args("role", "order"))]
    fn sort_order_for_url(&self, url: String) -> (String, String) {
        let Some(path) = uri_to_path(&url) else {
            return (
                dolphin_sort_role(SortKey::Name).to_owned(),
                SortDirection::Ascending.as_str().to_owned(),
            );
        };
        match ask(&self.tx, Query::SortOrder(path)) {
            Some(QueryReply::SortOrder { role, order }) => (role, order),
            _ => (
                dolphin_sort_role(SortKey::Name).to_owned(),
                SortDirection::Ascending.as_str().to_owned(),
            ),
        }
    }
}

struct MainWindowInterface {
    tx: Sender<DbusRequest>,
}

#[zbus::interface(name = "org.kde.dolphin.MainWindow")]
impl MainWindowInterface {
    #[zbus(name = "openDirectories")]
    fn open_directories(&self, urls: Vec<String>, _split_view: bool) {
        let paths = parse_uris(&urls);
        if !paths.is_empty() {
            send(&self.tx, DbusRequest::OpenDirectories(paths));
        }
    }

    #[zbus(name = "openFiles")]
    fn open_files(&self, urls: Vec<String>, _split_view: bool) {
        let paths = parse_uris(&urls);
        if !paths.is_empty() {
            send(&self.tx, DbusRequest::ShowItems(paths));
        }
    }

    #[zbus(name = "activateWindow")]
    fn activate_window(&self, _activation_token: String) {
        send(&self.tx, DbusRequest::ActivateWindow);
    }

    #[zbus(name = "isActiveWindow")]
    fn is_active_window(&self) -> bool {
        matches!(
            ask(&self.tx, Query::IsActiveWindow),
            Some(QueryReply::Bool(true))
        )
    }

    #[zbus(name = "isUrlOpen")]
    fn is_url_open(&self, url: String) -> bool {
        let Some(path) = uri_to_path(&url) else {
            return false;
        };
        matches!(
            ask(&self.tx, Query::IsUrlOpen(path)),
            Some(QueryReply::Bool(true))
        )
    }

    #[zbus(name = "isItemVisibleInAnyView")]
    fn is_item_visible_in_any_view(&self, url: String) -> bool {
        let Some(path) = uri_to_path(&url) else {
            return false;
        };
        matches!(
            ask(&self.tx, Query::IsItemVisible(path)),
            Some(QueryReply::Bool(true))
        )
    }

    #[zbus(name = "pasteIntoFolder")]
    fn paste_into_folder(&self) {
        send(&self.tx, DbusRequest::PasteIntoFolder);
    }

    #[zbus(name = "quit")]
    fn quit(&self) {
        send(&self.tx, DbusRequest::CloseWindow);
    }
}

/// Starts the D-Bus service thread and returns the receiver of foreground
/// requests. Returns `None` if the thread cannot be spawned; bus failures are
/// logged and leave the application running without D-Bus integration.
pub fn spawn_service() -> Option<async_channel::Receiver<DbusRequest>> {
    let (tx, rx) = async_channel::unbounded();
    let spawned = std::thread::Builder::new()
        .name("stoa-dbus".to_owned())
        .spawn(move || {
            if let Err(error) = run_service(tx) {
                tracing::debug!("D-Bus service unavailable: {error}");
            }
        });
    match spawned {
        Ok(_) => Some(rx),
        Err(error) => {
            tracing::debug!("failed to start D-Bus service thread: {error}");
            None
        }
    }
}

fn run_service(tx: Sender<DbusRequest>) -> Result<()> {
    let connection = zbus::blocking::connection::Builder::session()?
        .serve_at(
            FILE_MANAGER_PATH,
            FileManagerInterface { tx: tx.clone() },
        )?
        .serve_at(DOLPHIN_PATH, MainWindowInterface { tx })?
        .build()?;

    // Cooperate with a running Dolphin daemon: own the well-known name only
    // when it is free instead of stealing or queueing behind it.
    request_name(&connection, FILE_MANAGER_NAME);
    let pid = std::process::id();
    request_name(&connection, &dolphin_instance_name(pid));
    request_name(&connection, &stoa_instance_name(pid));

    // The connection's internal executor dispatches calls; keep the
    // connection alive for the lifetime of the process.
    loop {
        std::thread::park();
    }
}

/// Per-instance service name Dolphin's `KDBusService` uses, so desktop tools
/// that discover Dolphin windows find Stoa's `MainWindow` interface too.
fn dolphin_instance_name(pid: u32) -> String {
    format!("org.kde.dolphin-{pid}")
}

fn stoa_instance_name(pid: u32) -> String {
    format!("org.kde.stoa-{pid}")
}

fn request_name(connection: &Connection, name: &str) {
    match connection.request_name_with_flags(name, RequestNameFlags::DoNotQueue.into()) {
        Ok(reply) => tracing::debug!(name, ?reply, "requested D-Bus name"),
        Err(error) => tracing::debug!(name, %error, "could not request D-Bus name"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_file_uris_and_localhost_authority() {
        assert_eq!(
            uri_to_path("file:///home/user/My%20File.txt"),
            Some(PathBuf::from("/home/user/My File.txt"))
        );
        assert_eq!(
            uri_to_path("file://localhost/home/user/a%2Bb"),
            Some(PathBuf::from("/home/user/a+b"))
        );
        assert_eq!(
            uri_to_path("file:/tmp/plain"),
            Some(PathBuf::from("/tmp/plain"))
        );
    }

    #[test]
    fn rejects_remote_authorities_malformed_escapes_and_relative_input() {
        assert_eq!(uri_to_path("file://server/share/file"), None);
        assert_eq!(uri_to_path("file:///tmp/bad%2"), None);
        assert_eq!(uri_to_path("file:///tmp/bad%XX"), None);
        assert_eq!(uri_to_path("relative/path"), None);
        assert_eq!(uri_to_path(""), None);
        assert_eq!(uri_to_path("http://example.com/file"), None);
    }

    #[test]
    fn decodes_non_utf8_paths_to_raw_bytes() {
        let path = uri_to_path("file:///tmp/%FF%FEname").unwrap();
        assert_eq!(path.as_os_str().as_encoded_bytes(), b"/tmp/\xff\xfename");
    }

    #[test]
    fn parse_uris_skips_invalid_and_duplicate_entries() {
        let uris = vec![
            "file:///tmp/a".to_owned(),
            "file:///tmp/a".to_owned(),
            "file://remote/tmp/b".to_owned(),
            "/tmp/c".to_owned(),
        ];
        assert_eq!(
            parse_uris(&uris),
            vec![PathBuf::from("/tmp/a"), PathBuf::from("/tmp/c")]
        );
    }

    #[test]
    fn maps_sort_keys_to_dolphin_roles() {
        assert_eq!(dolphin_sort_role(SortKey::Name), "name");
        assert_eq!(dolphin_sort_role(SortKey::Size), "size");
        assert_eq!(dolphin_sort_role(SortKey::Modified), "modificationtime");
        assert_eq!(dolphin_sort_role(SortKey::Created), "creationtime");
        assert_eq!(dolphin_sort_role(SortKey::Accessed), "accesstime");
        assert_eq!(dolphin_sort_role(SortKey::Kind), "type");
    }

    #[test]
    fn file_manager_methods_forward_valid_requests() {
        let (tx, rx) = async_channel::unbounded();
        let iface = FileManagerInterface { tx };
        iface.show_folders(
            vec!["file:///tmp/dir".into(), "not-a-path".into()],
            String::new(),
        );
        assert!(matches!(
            rx.try_recv().unwrap(),
            DbusRequest::OpenDirectories(paths) if paths == vec![PathBuf::from("/tmp/dir")]
        ));
        iface.show_items(vec!["file:///tmp/file.txt".into()], String::new());
        assert!(matches!(
            rx.try_recv().unwrap(),
            DbusRequest::ShowItems(paths) if paths == vec![PathBuf::from("/tmp/file.txt")]
        ));
        iface.show_item_properties(vec!["file:///tmp/file.txt".into()], String::new());
        assert!(matches!(
            rx.try_recv().unwrap(),
            DbusRequest::ShowItemProperties(paths)
                if paths == vec![PathBuf::from("/tmp/file.txt")]
        ));
        iface.trash(vec!["file:///tmp/file.txt".into()]);
        assert!(matches!(
            rx.try_recv().unwrap(),
            DbusRequest::Trash(paths) if paths == vec![PathBuf::from("/tmp/file.txt")]
        ));
        iface.show_folders(vec!["file://remote/tmp".into()], String::new());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn main_window_methods_forward_requests() {
        let (tx, rx) = async_channel::unbounded();
        let iface = MainWindowInterface { tx };
        iface.open_directories(vec!["file:///tmp".into()], false);
        assert!(matches!(
            rx.try_recv().unwrap(),
            DbusRequest::OpenDirectories(paths) if paths == vec![PathBuf::from("/tmp")]
        ));
        iface.open_files(vec!["file:///tmp/a".into()], false);
        assert!(matches!(
            rx.try_recv().unwrap(),
            DbusRequest::ShowItems(paths) if paths == vec![PathBuf::from("/tmp/a")]
        ));
        iface.paste_into_folder();
        assert!(matches!(
            rx.try_recv().unwrap(),
            DbusRequest::PasteIntoFolder
        ));
        iface.activate_window(String::new());
        assert!(matches!(rx.try_recv().unwrap(), DbusRequest::ActivateWindow));
        iface.quit();
        assert!(matches!(rx.try_recv().unwrap(), DbusRequest::CloseWindow));
    }

    #[test]
    fn instance_names_include_the_process_id() {
        assert_eq!(dolphin_instance_name(4242), "org.kde.dolphin-4242");
        assert_eq!(stoa_instance_name(4242), "org.kde.stoa-4242");
    }

    #[test]
    fn query_fallbacks_are_safe_defaults() {
        assert_eq!(
            QueryReply::default_for(&Query::IsActiveWindow),
            QueryReply::Bool(false)
        );
        assert_eq!(
            QueryReply::default_for(&Query::SortOrder(PathBuf::from("/"))),
            QueryReply::SortOrder {
                role: "name".to_owned(),
                order: "ascending".to_owned(),
            }
        );
    }
}
