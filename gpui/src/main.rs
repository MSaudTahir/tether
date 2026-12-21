//! Tether, drawn with GPUI: the phones it can see and each one's details, apps, photos, files and
//! settings (home.rs), and the Desktop mode, where the phone becomes a computer: apps in their own
//! windows (each on its own virtual display on the phone), file explorers for the phone and this
//! computer, a launcher, notifications and a taskbar (desktop.rs).
//!
//!     cargo run --release -- [serial]
//!     ./bundle.sh    # build/Tether.app
//!
//! Uses the Tether app's data folder (its downloaded scrcpy and adb choice).

mod audio;
mod desktop;
mod files;
mod home;
mod icons;
mod phone;
mod preview;
mod settings;
mod ui;
mod video;

use std::sync::Arc;

use gpui::{px, size, App, AppContext, Bounds, TaskExt, TitlebarOptions, WindowBounds, WindowOptions};
use gpui_platform::application;
use tether_core::Core;

pub fn data_dir() -> std::path::PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "LOCALAPPDATA" } else { "HOME" }).map(std::path::PathBuf::from).unwrap_or_default();
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/io.github.msaudtahir.Tether")
    } else if cfg!(windows) {
        home.join("Tether")
    } else {
        std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| home.join(".local/share")).join("tether")
    }
}

fn main() {
    // Warnings and errors to the terminal; RUST_LOG=info (or debug) shows more.
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let data_dir = data_dir();
    let core: Arc<Core> = Core::new(data_dir.to_string_lossy().into());
    let wanted = std::env::args().nth(1).filter(|a| !a.starts_with("-psn"));

    application().with_assets(icons::Assets).run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1180.0), px(780.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("Tether".into()), ..Default::default() }),
            window_min_size: Some(size(px(820.0), px(560.0))),
            ..Default::default()
        };
        let (core, wanted, data_dir) = (core.clone(), wanted.clone(), data_dir.clone());
        cx.open_window(options, move |window, cx| cx.new(|cx| home::Home::new(core, wanted, data_dir, window, cx))).detach_and_log_err(cx);
        // Quit when the last window closes.
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
