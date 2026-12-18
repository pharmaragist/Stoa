//! KDE Connect devices and file transfer over the session D-Bus daemon.
//!
//! Calls are blocking and belong on a background executor; the sidebar polls
//! discovery and the context menu reads the last snapshot synchronously.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use serde::Serialize;
use zbus::blocking::Connection;
use zbus::zvariant::DynamicType;

use crate::extensions::{
    Extension, ExtensionMenu, ExtensionMenuEntry, ExtensionSnapshot, ExtensionSidebarItem,
};

const DAEMON_DEST: &str = "org.kde.kdeconnect";
const DAEMON_PATH: &str = "/modules/kdeconnect";
const DEVICES_PATH: &str = "/modules/kdeconnect/devices";
const DAEMON_IFACE: &str = "org.kde.kdeconnect.daemon";
const DEVICE_IFACE: &str = "org.kde.kdeconnect.device";
const SFTP_IFACE: &str = "org.kde.kdeconnect.device.sftp";
const SHARE_IFACE: &str = "org.kde.kdeconnect.device.share";
const SFTP_PLUGIN: &str = "kdeconnect_sftp";
const SHARE_PLUGIN: &str = "kdeconnect_share";

const DISCOVERY_TIMEOUT: Duration = Duration::from_millis(1500);
const MOUNT_TIMEOUT: Duration = Duration::from_secs(20);
const SHARE_TIMEOUT: Duration = Duration::from_secs(5);

/// A paired, reachable KDE Connect device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub share: bool,
    pub mount_point: Option<PathBuf>,
}

/// KDE Connect integration exposed through Stoa's generic extension API.
pub struct KdeConnectExtension;

impl Extension for KdeConnectExtension {
    fn id(&self) -> &'static str {
        "kdeconnect"
    }

    fn sidebar_title(&self) -> &'static str {
        "Devices"
    }

    fn refresh(&self) -> ExtensionSnapshot {
        let devices = discover();
        let items = devices
            .iter()
            .map(|device| ExtensionSidebarItem {
                id: device.id.clone(),
                label: device.name.clone(),
                icon: crate::system_icons::SIDEBAR_KDE_DEVICE_ICON.to_owned(),
                path: device.mount_point.clone(),
            })
            .collect();
        let entries: Vec<ExtensionMenuEntry> = devices
            .iter()
            .filter(|device| device.share)
            .map(|device| ExtensionMenuEntry {
                label: format!("Send to '{}' via KDE Connect", device.name),
                command: device.id.clone(),
                icon: None,
            })
            .collect();
        let menus = if entries.is_empty() {
            Vec::new()
        } else {
            vec![ExtensionMenu {
                plugin: self.id().to_owned(),
                label: "Send via KDE Connect".to_owned(),
                entries,
            }]
        };
        ExtensionSnapshot { items, menus }
    }

    fn open(&self, item_id: &str) -> Result<PathBuf, String> {
        mount_device(item_id)
    }

    fn run(&self, command: &str, paths: &[PathBuf]) -> Result<String, String> {
        share_paths(command, paths)?;
        Ok("Sent via KDE Connect".to_owned())
    }
}

/// Lists paired, reachable devices. Returns an empty list when KDE Connect is
/// not running on the session bus.
pub fn discover() -> Vec<Device> {
    let Ok(connection) = connect(DISCOVERY_TIMEOUT) else {
        return Vec::new();
    };
    if !daemon_available(&connection) {
        return Vec::new();
    }
    discover_with(&connection).unwrap_or_default()
}

/// Mounts a device's SFTP share if needed and returns its local mount point.
pub fn mount_device(id: &str) -> Result<PathBuf, String> {
    let connection = connect(MOUNT_TIMEOUT).map_err(|e| format!("KDE Connect unavailable: {e}"))?;
    if !daemon_available(&connection) {
        return Err("KDE Connect is not running".to_owned());
    }
    let device = device_object_path(id)?;
    let sftp = format!("{device}/sftp");
    let mounted = bool_call(&connection, &sftp, SFTP_IFACE, "isMounted", &()).unwrap_or(false);
    if !mounted {
        let reply = call_method(&connection, &sftp, SFTP_IFACE, "mountAndWait", &())
            .map_err(|e| format!("Could not mount device: {e}"))?;
        let started = reply
            .body()
            .deserialize::<bool>()
            .map_err(|e| format!("Could not read mount result: {e}"))?;
        if !started && !bool_call(&connection, &sftp, SFTP_IFACE, "isMounted", &()).unwrap_or(false)
        {
            let error = string_call(&connection, &sftp, SFTP_IFACE, "getMountError", &())
                .unwrap_or_default();
            return Err(if error.is_empty() {
                "Could not mount device".to_owned()
            } else {
                error
            });
        }
    }
    let mount_point = string_call(&connection, &sftp, SFTP_IFACE, "mountPoint", &())
        .map_err(|e| format!("Could not read mount point: {e}"))?;
    if mount_point.is_empty() {
        return Err("KDE Connect device has no mount point".to_owned());
    }
    Ok(PathBuf::from(mount_point))
}

/// Sends files to a device through its KDE Connect share plugin.
pub fn share_paths(id: &str, paths: &[PathBuf]) -> Result<(), String> {
    let urls = share_urls_for(paths);
    if urls.is_empty() {
        return Err("Nothing to send".to_owned());
    }
    let connection = connect(SHARE_TIMEOUT).map_err(|e| format!("KDE Connect unavailable: {e}"))?;
    if !daemon_available(&connection) {
        return Err("KDE Connect is not running".to_owned());
    }
    let share = format!("{}/share", device_object_path(id)?);
    call_method(&connection, &share, SHARE_IFACE, "shareUrls", &urls)
        .map_err(|e| format!("Could not send files: {e}"))?;
    Ok(())
}

fn share_urls_for(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .map(|path| crate::pathcode::file_uri(path))
        .collect()
}

fn connect(timeout: Duration) -> zbus::Result<Connection> {
    zbus::blocking::connection::Builder::session()?
        .method_timeout(timeout)
        .build()
}

fn daemon_available(connection: &Connection) -> bool {
    let reply = connection.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "NameHasOwner",
        &(DAEMON_DEST),
    );
    reply
        .ok()
        .and_then(|reply| reply.body().deserialize::<bool>().ok())
        .unwrap_or(false)
}

fn discover_with(connection: &Connection) -> zbus::Result<Vec<Device>> {
    let reply = call_method(
        connection,
        DAEMON_PATH,
        DAEMON_IFACE,
        "deviceNames",
        &(true, true),
    )?;
    let names: HashMap<String, String> = reply.body().deserialize()?;
    let mut devices = Vec::with_capacity(names.len());
    for (id, name) in names {
        let Ok(device_path) = device_object_path(&id) else {
            continue;
        };
        let sftp = bool_call(
            connection,
            &device_path,
            DEVICE_IFACE,
            "isPluginEnabled",
            &SFTP_PLUGIN,
        )
        .unwrap_or(false);
        let share = bool_call(
            connection,
            &device_path,
            DEVICE_IFACE,
            "isPluginEnabled",
            &SHARE_PLUGIN,
        )
        .unwrap_or(false);
        let sftp_path = format!("{device_path}/sftp");
        let mount_point = sftp
            .then(|| string_call(connection, &sftp_path, SFTP_IFACE, "mountPoint", &()).ok())
            .flatten()
            .filter(|point| !point.is_empty())
            .map(PathBuf::from);
        devices.push(Device {
            id,
            name,
            share,
            mount_point,
        });
    }
    devices.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(devices)
}

fn device_object_path(id: &str) -> Result<String, String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err("Invalid KDE Connect device id".to_owned());
    }
    Ok(format!("{DEVICES_PATH}/{id}"))
}

fn call_method<B>(
    connection: &Connection,
    path: &str,
    interface: &str,
    method: &str,
    body: &B,
) -> zbus::Result<zbus::Message>
where
    B: Serialize + DynamicType,
{
    connection.call_method(Some(DAEMON_DEST), path, Some(interface), method, body)
}

fn bool_call(
    connection: &Connection,
    path: &str,
    interface: &str,
    method: &str,
    body: &(impl Serialize + DynamicType),
) -> zbus::Result<bool> {
    let reply = call_method(connection, path, interface, method, body)?;
    reply.body().deserialize()
}

fn string_call(
    connection: &Connection,
    path: &str,
    interface: &str,
    method: &str,
    body: &(impl Serialize + DynamicType),
) -> zbus::Result<String> {
    let reply = call_method(connection, path, interface, method, body)?;
    reply.body().deserialize()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_and_validates_device_object_paths() {
        assert_eq!(
            device_object_path("c39bb0e3396e4140a454c06202578229").unwrap(),
            "/modules/kdeconnect/devices/c39bb0e3396e4140a454c06202578229"
        );
        assert!(device_object_path("").is_err());
        assert!(device_object_path("../other").is_err());
        assert!(device_object_path("bad/id").is_err());
    }

    #[test]
    fn share_urls_are_percent_encoded_file_uris() {
        let urls = share_urls_for(&[
            PathBuf::from("/home/ada/My File.txt"),
            PathBuf::from("/tmp/plain"),
        ]);
        assert_eq!(
            urls,
            vec![
                "file:///home/ada/My%20File.txt".to_owned(),
                "file:///tmp/plain".to_owned(),
            ]
        );
    }
}
