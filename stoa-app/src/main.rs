use gpui::{App, WindowingModes};
use gpui_platform::linux;
use stoa_app::theme::init_theme;
use tracing_subscriber::EnvFilter;

mod platform;
#[cfg(feature = "profiler")]
mod profile;
mod workspace;

use stoa_app::{
    actions, chrome, clipboard, dbus, dialogs, display, dnd, extensions, filter, keymap,
    list, nav, open_with, path_memory, preview, settings, sidebar, tabs,
};

const APP_ID: &str = "stoa";

/// Diagnostics belong on stderr. Picker mode owns stdout: the chosen path is
/// the only line a caller may read. Warnings from font discovery are off by
/// default because malformed variable fonts on the host are not actionable.
fn init_logging() {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn,fontdb=error"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false)
        .init();
}

fn main() {
    if stoa_app::elevated::is_helper() {
        let args = std::env::args_os().skip(2).collect::<Vec<_>>();
        std::process::exit(stoa_app::elevated::run(&args));
    }
    init_logging();
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!("stoa requires a Wayland session");
        std::process::exit(1);
    }

    let socket_path = platform::runtime_socket_path();
    let launch = platform::initial_launch();
    let launch_mode = launch.mode;
    let restore_paths = launch_mode == platform::LaunchMode::Browse && !launch.explicit_path;
    let launch_path = launch.path;

    // A picker owns its process: forwarding it to a running browser would
    // strand the calling app waiting for a path that never arrives.
    let forward_target = launch.explicit_path.then_some(launch_path.as_path());
    if launch_mode == platform::LaunchMode::Browse
        && platform::forward_to_running(&socket_path, forward_target)
    {
        std::process::exit(0);
    }

    let rx = (launch_mode == platform::LaunchMode::Browse)
        .then(|| platform::open_listener(&socket_path).expect("open stoa socket"));
    let dbus_rx = (launch_mode == platform::LaunchMode::Browse)
        .then(dbus::spawn_service)
        .flatten();

    // Discovery is started on its own thread and never joined: the window can
    // open immediately, and the context menu picks the index up when ready.
    stoa_app::open_with::spawn_discovery();
    linux(WindowingModes::WAYLAND)
        .with_assets(stoa_app::system_icons::SystemIcons)
        .run(move |cx: &mut App| {
            // Seed the theme with KDE's configured families before
            // gpui-component builds its default one, so the first frame
            // matches the desktop and never requests `.SystemUIFont`.
            stoa_app::theme::resolve_fonts(cx);
            gpui_component::init(cx);
            stoa_app::system_icons::install(cx);
            if let Err(error) = init_theme(cx) {
                eprintln!("theme initialization failed: {error}");
            }
            dialogs::init(cx);
            workspace::open_window(cx, launch_path.clone(), launch_mode, restore_paths);

            if let Some(rx) = rx {
                cx.spawn(async move |cx| {
                    while let Ok(request) = rx.recv().await {
                        cx.update(|cx| {
                            workspace::open_window(
                                cx,
                                request.path,
                                platform::LaunchMode::Browse,
                                request.restore_paths,
                            );
                        });
                    }
                })
                .detach();
            }

            if let Some(rx) = dbus_rx {
                cx.spawn(async move |cx| {
                    while let Ok(request) = rx.recv().await {
                        cx.update(|cx| workspace::handle_dbus_request(cx, request));
                    }
                })
                .detach();
            }
        });
}
