//! Tether's main window: the phones it can see, and for each one its details, clipboard,
//! notifications, apps, photos, files and settings, with the Desktop mode a click away. Also
//! pairs phones over Wi-Fi, fetches scrcpy when it's missing, and holds Tether's own settings.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    div, img, prelude::*, px, rgb, size, AnyElement, Bounds, ClipboardItem, Context, Entity, FocusHandle, KeyDownEvent, SharedString, PathPromptOptions, TitlebarOptions, Window,
    WindowBounds, WindowHandle, WindowOptions,
};
use tether_core::client::SERVER_VERSION;
use tether_core::{AdbCandidate, Core, Device, DeviceApp, Photo, RebootMode};

use crate::desktop::{self, Desktop};
use crate::files::{FilesView, PreviewFile, Side};
use crate::phone::Phone;
use crate::settings::{Section, SettingsView};
use crate::ui::{self, button, filled_button, icon};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Overview,
    Apps,
    Photos,
    Files,
    Settings,
}

const TABS: [(Tab, &str, &str); 5] = [
    (Tab::Overview, "phone", "Overview"),
    (Tab::Apps, "apps", "Apps"),
    (Tab::Photos, "image", "Photos"),
    (Tab::Files, "folder", "Files"),
    (Tab::Settings, "settings", "Settings"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Phone,
    Pair,
    Tether,
}

/// The first-run walkthrough's steps.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd)]
enum Step {
    Scrcpy,
    Adb,
    Connect,
}

const STEPS: [Step; 3] = [Step::Scrcpy, Step::Adb, Step::Connect];

/// The Wi-Fi pairing form's fields.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    PairAddress,
    Code,
    Connect,
}

/// One phone's page, made when the phone is picked.
struct PhonePage {
    serial: String,
    phone: Entity<Phone>,
    tab: Tab,
    apps: Option<Result<Vec<DeviceApp>, String>>,
    show_system: bool,
    picked_app: Option<String>,
    /// An app action waiting for a yes: ("clear" | "uninstall", package).
    confirm: Option<(&'static str, String)>,
    photos: Option<Result<Vec<Photo>, String>>,
    files: Entity<FilesView>,
    settings: Entity<SettingsView>,
}

pub struct Home {
    core: Arc<Core>,
    data_dir: PathBuf,
    focus: FocusHandle,
    devices: Vec<Device>,
    /// Why phones can't be shown: no scrcpy, or one Tether's client doesn't speak to.
    scrcpy_problem: Option<String>,
    downloading: bool,
    download_error: Option<String>,
    /// The walkthrough, while it's showing.
    setup: Option<Step>,
    selected: Option<String>,
    page: Page,
    current: Option<PhonePage>,
    fields: [String; 3],
    field: Field,
    pairing: bool,
    notice: Option<SharedString>,
    desktops: HashMap<String, WindowHandle<Desktop>>,
    adb: Vec<AdbCandidate>,
}

impl Home {
    pub fn new(core: Arc<Core>, wanted: Option<String>, data_dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // Phones come and go: look every two seconds.
        cx.spawn_in(window, async move |this, cx| {
            let mut wanted = wanted;
            // The scrcpy last checked: checking can mean running it, so only when it changes.
            let mut checked: Option<(Option<String>, Option<String>)> = None;
            loop {
                let Ok(core) = this.read_with(cx, |this, _| this.core.clone()) else { break };
                let last = checked.clone();
                let (devices, scrcpy, problem) = cx
                    .background_executor()
                    .spawn(async move {
                        let scrcpy = Some((core.scrcpy_path(), core.bundled_scrcpy_version()));
                        let problem = (scrcpy != last).then(|| core.client_problem());
                        (core.devices().unwrap_or_default(), scrcpy, problem)
                    })
                    .await;
                checked = scrcpy;
                let alive = this.update_in(cx, |this, window, cx| {
                    if let Some(problem) = problem {
                        // First run without a scrcpy Tether can use: fetch it right away.
                        let fetch = problem.is_some() && this.setup == Some(Step::Scrcpy);
                        this.scrcpy_problem = problem;
                        if fetch {
                            this.download_scrcpy(cx);
                        }
                    }
                    // Pick the phone asked for, else the first ready one, if none is picked.
                    let ready = |d: &&Device| d.state == "device";
                    let pick = match wanted.take() {
                        Some(w) => devices.iter().filter(ready).find(|d| d.serial == w).map(|d| d.serial.clone()),
                        None => None,
                    }
                    .or_else(|| if this.selected.is_none() { devices.iter().find(ready).map(|d| d.serial.clone()) } else { None });
                    this.devices = devices;
                    if let Some(serial) = pick {
                        this.select(serial, window, cx);
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        })
        .detach();
        let adb = core.adb_candidates();
        let setup = core.needs_setup();
        let mut home = Home {
            core,
            data_dir,
            focus,
            devices: Vec::new(),
            scrcpy_problem: None,
            downloading: false,
            download_error: None,
            setup: None,
            selected: None,
            page: Page::Phone,
            current: None,
            fields: Default::default(),
            field: Field::PairAddress,
            pairing: false,
            notice: None,
            desktops: HashMap::new(),
            adb,
        };
        if setup {
            home.start_setup(cx);
        }
        home
    }

    /// Shows the walkthrough.
    fn start_setup(&mut self, cx: &mut Context<Self>) {
        self.setup = Some(Step::Scrcpy);
        self.adb = self.core.adb_candidates();
        cx.notify();
    }

    fn show_step(&mut self, step: Step, cx: &mut Context<Self>) {
        self.setup = Some(step);
        // The downloaded scrcpy brings an adb with it.
        self.adb = self.core.adb_candidates();
        cx.notify();
    }

    fn finish_setup(&mut self, page: Page, cx: &mut Context<Self>) {
        let mut config = self.core.config();
        config.setup_done = true;
        if let Err(e) = self.core.save_config(config) {
            self.show_notice(format!("Couldn't save the settings: {e}"), cx);
        }
        self.setup = None;
        self.page = page;
        cx.notify();
    }

    /// Picks a scrcpy that's already on this computer.
    fn choose_scrcpy(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Use This scrcpy".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let Ok(core) = this.read_with(cx, |this, _| this.core.clone()) else { return };
            // Try it, and go back if it's not one Tether can use.
            let problem = cx
                .background_executor()
                .spawn(async move {
                    let old = core.config();
                    let mut config = old.clone();
                    config.scrcpy = path.to_string_lossy().into_owned();
                    core.save_config(config).map_err(|e| e.to_string())?;
                    match core.client_problem() {
                        None => Ok(()),
                        Some(problem) => {
                            let _ = core.save_config(old);
                            Err(problem)
                        }
                    }
                })
                .await
                .err();
            let _ = this.update(cx, |this, cx| {
                if problem.is_none() {
                    this.scrcpy_problem = None;
                }
                this.download_error = problem;
                cx.notify();
            });
        })
        .detach();
    }

    fn select(&mut self, serial: String, _window: &mut Window, cx: &mut Context<Self>) {
        self.page = Page::Phone;
        self.selected = Some(serial.clone());
        if self.current.as_ref().is_some_and(|c| c.serial == serial) {
            return cx.notify();
        }
        let ready = self.devices.iter().any(|d| d.serial == serial && d.state == "device");
        if !ready {
            self.current = None;
            return cx.notify();
        }
        let core = self.core.clone();
        let phone = cx.new(|cx| Phone::new(core.clone(), serial.clone(), cx));
        let files = cx.new(|cx| FilesView::new(core.clone(), serial.clone(), Side::Phone, cx));
        cx.subscribe(&files, |_, _, event: &PreviewFile, cx| desktop::open_preview_window(event.file.clone(), event.siblings.clone(), cx)).detach();
        let settings = cx.new(|cx| SettingsView::new(phone.clone(), Section::Network, 0, None, cx));
        cx.observe(&phone, |_, _, cx| cx.notify()).detach();
        self.current = Some(PhonePage { serial, phone, tab: Tab::Overview, apps: None, show_system: false, picked_app: None, confirm: None, photos: None, files, settings });
        cx.notify();
    }

    fn device_name(&self, cx: &gpui::App) -> String {
        let Some(page) = &self.current else { return String::new() };
        page.phone.read(cx).info.as_ref().map(|i| i.model.clone()).unwrap_or_else(|| self.devices.iter().find(|d| d.serial == page.serial).map(|d| d.label.clone()).unwrap_or_default())
    }

    fn show_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        let Some(page) = self.current.as_mut() else { return };
        page.tab = tab;
        let (core, serial) = (self.core.clone(), page.serial.clone());
        match tab {
            Tab::Apps if page.apps.is_none() => {
                cx.spawn(async move |this, cx| {
                    let apps = cx.background_executor().spawn(async move { core.apps(serial, false).map_err(|e| e.to_string()) }).await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(page) = this.current.as_mut() {
                            page.apps = Some(apps);
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            Tab::Photos if page.photos.is_none() => {
                cx.spawn(async move |this, cx| {
                    let photos = cx.background_executor().spawn(async move { core.recent_photos(serial, 60).map_err(|e| e.to_string()) }).await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(page) = this.current.as_mut() {
                            page.photos = Some(photos);
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            _ => {}
        }
        cx.notify();
    }

    /// Runs `job` on the phone off the UI thread, then shows `done` (or what went wrong).
    fn run(&mut self, done: &'static str, job: impl FnOnce(&Core, String) -> tether_core::Result<()> + Send + 'static, cx: &mut Context<Self>) {
        let Some(serial) = self.current.as_ref().map(|c| c.serial.clone()) else { return };
        let core = self.core.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { job(&core, serial) }).await;
            let _ = this.update(cx, |this, cx| {
                this.show_notice(match result {
                    Ok(()) => done.to_string(),
                    Err(e) => e.to_string(),
                }, cx)
            });
        })
        .detach();
    }

    fn show_notice(&mut self, text: String, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        let text: SharedString = text.into();
        self.notice = Some(text.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice.as_ref() == Some(&text) {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Opens the Desktop mode for the current phone (or brings it forward).
    fn open_desktop(&mut self, cx: &mut Context<Self>) {
        let Some(serial) = self.current.as_ref().map(|c| c.serial.clone()) else { return };
        if let Some(handle) = self.desktops.get(&serial) {
            if handle.update(cx, |_, window, _| window.activate_window()).is_ok() {
                return;
            }
        }
        let name = self.device_name(cx);
        let model = self.devices.iter().find(|d| d.serial == serial).map(|d| d.label.clone()).unwrap_or_else(|| name.clone());
        let bounds = Bounds::centered(None, size(px(1440.0), px(900.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some(format!("{name} · Desktop").into()), ..Default::default() }),
            window_min_size: Some(size(px(800.0), px(560.0))),
            ..Default::default()
        };
        let (core, data_dir) = (self.core.clone(), self.data_dir.clone());
        let key = serial.clone();
        let opening = cx.open_window(options, move |window, cx| cx.new(|cx| Desktop::new(core, serial, name, model, data_dir, window, cx)));
        cx.spawn(async move |this, cx| {
            if let Ok(handle) = opening.await {
                let _ = this.update(cx, |this, _| this.desktops.insert(key, handle));
            }
        })
        .detach();
    }

    fn mirror(&mut self, cx: &mut Context<Self>) {
        let Some(serial) = self.current.as_ref().map(|c| c.serial.clone()) else { return };
        let name = self.device_name(cx);
        desktop::open_phone_window(self.core.clone(), serial, None, name, cx);
    }

    fn open_app(&mut self, app: &DeviceApp, cx: &mut Context<Self>) {
        let Some(serial) = self.current.as_ref().map(|c| c.serial.clone()) else { return };
        desktop::open_phone_window(self.core.clone(), serial, Some(app.package.clone()), app.name.clone(), cx);
    }

    fn go_wireless(&mut self, cx: &mut Context<Self>) {
        let Some(serial) = self.current.as_ref().map(|c| c.serial.clone()) else { return };
        let core = self.core.clone();
        self.show_notice("Switching to Wi-Fi…".into(), cx);
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { core.go_wireless(serial) }).await;
            let _ = this.update(cx, |this, cx| {
                this.show_notice(
                    match result {
                        Ok(address) => format!("Connected over Wi-Fi at {address}. You can unplug the cable."),
                        Err(e) => e.to_string(),
                    },
                    cx,
                )
            });
        })
        .detach();
    }

    fn screenshot(&mut self, cx: &mut Context<Self>) {
        let Some(serial) = self.current.as_ref().map(|c| c.serial.clone()) else { return };
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_default();
        let path = home.join("Desktop").join(format!("Phone {}.png", chrono::Local::now().format("%Y-%m-%d at %H.%M.%S")));
        let core = self.core.clone();
        cx.spawn(async move |this, cx| {
            let target = path.clone();
            let result = cx.background_executor().spawn(async move { core.screenshot(serial, target.to_string_lossy().into()) }).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => {
                    cx.reveal_path(&path);
                    this.show_notice("Screenshot saved to your Desktop".into(), cx);
                }
                Err(e) => this.show_notice(e.to_string(), cx),
            });
        })
        .detach();
    }

    fn send_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return self.show_notice("The computer's clipboard has no text".into(), cx) };
        self.run("Sent the clipboard to the phone", move |core, serial| core.set_phone_clipboard(serial, text), cx);
    }

    fn copy_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(serial) = self.current.as_ref().map(|c| c.serial.clone()) else { return };
        let core = self.core.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { core.phone_clipboard(serial) }).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Some(text)) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    this.show_notice("Copied the phone's clipboard".into(), cx);
                }
                Ok(None) => this.show_notice("The phone's clipboard is empty".into(), cx),
                Err(e) => this.show_notice(e.to_string(), cx),
            });
        })
        .detach();
    }

    fn open_link(&mut self, cx: &mut Context<Self>) {
        let link = cx.read_from_clipboard().and_then(|c| c.text()).map(|t| t.trim().to_string()).filter(|t| t.starts_with("http://") || t.starts_with("https://"));
        let Some(link) = link else { return self.show_notice("Copy a web link first".into(), cx) };
        self.run("Opened the link on the phone", move |core, serial| core.open_link(serial, link), cx);
    }

    fn app_action(&mut self, action: &'static str, package: String, cx: &mut Context<Self>) {
        match action {
            "info" => self.run("", move |core, serial| core.show_app_info(serial, package), cx),
            "stop" => self.run("Stopped", move |core, serial| core.force_stop(serial, package), cx),
            "clear" => self.run("Cleared the app's data", move |core, serial| core.clear_app_data(serial, package), cx),
            "uninstall" => {
                if let Some(page) = self.current.as_mut() {
                    if let Some(Ok(apps)) = page.apps.as_mut() {
                        apps.retain(|a| a.package != package);
                    }
                    page.picked_app = None;
                }
                self.run("Uninstalled", move |core, serial| core.uninstall_app(serial, package), cx)
            }
            _ => {}
        }
    }

    fn download_scrcpy(&mut self, cx: &mut Context<Self>) {
        if self.downloading {
            return;
        }
        self.downloading = true;
        self.download_error = None;
        let core = self.core.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    core.install_client_scrcpy().map_err(|e| e.to_string())?;
                    core.client_problem().map_or(Ok(()), Err)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.downloading = false;
                match result {
                    Ok(()) => {
                        this.scrcpy_problem = None;
                        this.show_notice(format!("scrcpy {SERVER_VERSION} is ready"), cx);
                    }
                    Err(e) => this.download_error = Some(format!("Couldn't download scrcpy: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn pair(&mut self, cx: &mut Context<Self>) {
        let [address, code, connect] = self.fields.clone().map(|f| f.trim().to_string());
        if (address.is_empty() || code.is_empty()) && connect.is_empty() {
            return self.show_notice("Fill in the pairing address and code, or an address to connect to".into(), cx);
        }
        self.pairing = true;
        let core = self.core.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if !address.is_empty() && !code.is_empty() {
                        core.pair(address, code)?;
                    }
                    if !connect.is_empty() {
                        core.connect(connect)?;
                    }
                    Ok::<_, tether_core::CoreError>(())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.pairing = false;
                match result {
                    Ok(()) => {
                        this.fields = Default::default();
                        this.page = Page::Phone;
                        this.show_notice("Paired. The phone shows up in a moment.".into(), cx);
                    }
                    Err(e) => this.show_notice(e.to_string(), cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn set_adb(&mut self, choice: String, cx: &mut Context<Self>) {
        let mut config = self.core.config();
        config.adb = choice;
        match self.core.save_config(config) {
            Ok(()) => self.show_notice("adb changed".into(), cx),
            Err(e) => self.show_notice(e.to_string(), cx),
        }
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Pair {
            return;
        }
        let index = self.field as usize;
        let key = event.keystroke.key.as_str();
        match key {
            "tab" => {
                let order = [Field::PairAddress, Field::Code, Field::Connect];
                let step = if event.keystroke.modifiers.shift { 2 } else { 1 };
                self.field = order[(index + step) % 3];
            }
            "enter" => self.pair(cx),
            "backspace" => {
                self.fields[index].pop();
            }
            "escape" => self.page = Page::Phone,
            "v" if event.keystroke.modifiers.platform => {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.fields[index].push_str(text.trim());
                }
            }
            _ => {
                if event.keystroke.modifiers.platform || event.keystroke.modifiers.control {
                    return;
                }
                match &event.keystroke.key_char {
                    Some(c) => self.fields[index].push_str(c),
                    None => return,
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    // Drawing.

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().flex().flex_col().gap_1();
        for device in &self.devices {
            let selected = self.page == Page::Phone && self.selected.as_deref() == Some(device.serial.as_str());
            let serial = device.serial.clone();
            let state = match device.state.as_str() {
                "device" => if device.wireless { "Wi-Fi" } else { "USB" }.to_string(),
                "unauthorized" => "Allow USB debugging on the phone".into(),
                other => other.to_string(),
            };
            list = list.child(
                div()
                    .id(SharedString::from(format!("device-{}", device.serial)))
                    .px_3()
                    .py_2()
                    .rounded_2xl()
                    .flex()
                    .items_center()
                    .gap_3()
                    .cursor_pointer()
                    .bg(rgb(if selected { ui::SELECTED } else { ui::PANEL }))
                    .hover(|s| s.bg(rgb(if selected { ui::SELECTED } else { ui::ROW_HOVER })))
                    .child(icon(if device.wireless { "wifi" } else { "cable" }, 18.0, if device.state == "device" { ui::ACCENT } else { ui::DIM }))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_sm().font_weight(gpui::FontWeight::MEDIUM).truncate().child(device.label.clone()))
                            .child(div().text_xs().text_color(rgb(ui::DIM)).truncate().child(state)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| this.select(serial.clone(), window, cx))),
            );
        }
        if self.devices.is_empty() {
            list = list.child(div().px_3().py_2().text_xs().text_color(rgb(ui::DIM)).child("No phones yet. Plug one in with USB debugging on, or pair over Wi-Fi."));
        }
        let nav = |id: &'static str, glyph: &'static str, label: &'static str, page: Page, current: Page| {
            div()
                .id(id)
                .px_3()
                .py_2()
                .rounded_2xl()
                .flex()
                .items_center()
                .gap_3()
                .cursor_pointer()
                .when(page == current, |d| d.bg(rgb(ui::SELECTED)))
                .hover(|s| s.bg(rgb(ui::ROW_HOVER)))
                .child(icon(glyph, 18.0, ui::DIM))
                .child(div().text_sm().child(label))
        };
        div()
            .w(px(250.0))
            .flex_none()
            .h_full()
            .p_3()
            .flex()
            .flex_col()
            .gap_3()
            .bg(rgb(0x202125))
            .child(div().flex().items_center().gap_2().px_2().py_1().child(ui::app_icon("phone", 30.0, 0x284777, 0xd6e3ff)).child(div().text_lg().font_weight(gpui::FontWeight::SEMIBOLD).child("Tether")))
            .child(div().px_2().text_xs().text_color(rgb(ui::DIM)).child("PHONES"))
            .child(div().id("devices").flex_1().min_h_0().overflow_y_scroll().child(list))
            .child(nav("nav-pair", "wifi", "Pair over Wi-Fi", Page::Pair, self.page).on_click(cx.listener(|this, _, window, cx| {
                this.page = Page::Pair;
                this.field = Field::PairAddress;
                window.focus(&this.focus, cx);
                cx.notify();
            })))
            .child(nav("nav-tether", "settings", "Tether settings", Page::Tether, self.page).on_click(cx.listener(|this, _, _, cx| {
                this.page = Page::Tether;
                this.adb = this.core.adb_candidates();
                cx.notify();
            })))
    }

    fn card(title: &'static str) -> gpui::Div {
        div().p_4().rounded_3xl().bg(rgb(ui::PANEL)).flex().flex_col().gap_3().child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
    }

    fn row(label: &'static str, value: String) -> gpui::Div {
        div().flex().justify_between().gap_4().text_sm().child(div().text_color(rgb(ui::DIM)).child(label)).child(div().truncate().child(value))
    }

    fn meter(label: &'static str, used: u64, total: u64) -> gpui::Div {
        let fraction = if total > 0 { used as f32 / total as f32 } else { 0.0 };
        let gb = |b: u64| format!("{:.1} GB", b as f64 / 1e9);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(Self::row(label, format!("{} of {}", gb(used), gb(total))))
            .child(div().h(px(6.0)).rounded_full().bg(rgb(0x3a3b42)).child(div().h_full().rounded_full().bg(rgb(ui::ACCENT)).w(gpui::relative(fraction.clamp(0.0, 1.0)))))
    }

    fn overview(&self, page: &PhonePage, cx: &mut Context<Self>) -> AnyElement {
        let phone = page.phone.read(cx);
        let details = match &phone.info {
            Some(i) => Self::card("About this phone")
                .child(Self::row("Model", i.model.clone()))
                .child(Self::row("Android", format!("{} (SDK {})", i.android, i.sdk)))
                .child(Self::row("Battery", format!("{}% · {}", i.battery, i.power)))
                .child(Self::row("Screen", i.screen.clone()))
                .child(Self::meter("Storage", i.storage_used, i.storage_total))
                .child(Self::meter("Memory in use", i.memory_total.saturating_sub(i.memory_available), i.memory_total)),
            None => Self::card("About this phone").child(div().text_sm().text_color(rgb(ui::DIM)).child("Reading…")),
        };
        let actions = Self::card("Quick actions").child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(button("send-clip", "Send clipboard").child(icon("upload", 15.0, 0xdae2f9)).on_click(cx.listener(|this, _, _, cx| this.send_clipboard(cx))))
                .child(button("copy-clip", "Copy phone clipboard").child(icon("download", 15.0, 0xdae2f9)).on_click(cx.listener(|this, _, _, cx| this.copy_clipboard(cx))))
                .child(button("open-link", "Open copied link").child(icon("open", 15.0, 0xdae2f9)).on_click(cx.listener(|this, _, _, cx| this.open_link(cx))))
                .child(button("shot", "Screenshot").child(icon("screenshot", 15.0, 0xdae2f9)).on_click(cx.listener(|this, _, _, cx| this.screenshot(cx))))
                .child(button("reboot", "Restart phone").child(icon("power", 15.0, 0xdae2f9)).on_click(cx.listener(|this, _, _, cx| {
                    if let Some(page) = this.current.as_mut() {
                        page.confirm = Some(("reboot", String::new()));
                    }
                    cx.notify();
                }))),
        );
        let mut notes = Self::card("Notifications");
        if phone.notifications.is_empty() {
            notes = notes.child(div().text_sm().text_color(rgb(ui::DIM)).child("Nothing new."));
        }
        for n in phone.notifications.iter().take(30) {
            let key = n.key.clone();
            notes = notes.child(
                div()
                    .id(SharedString::from(format!("note-{}", n.key)))
                    .p_2()
                    .rounded_xl()
                    .flex()
                    .gap_3()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(ui::ROW_HOVER)))
                    .child(match &n.icon_path {
                        Some(path) => img(PathBuf::from(path)).size(px(28.0)).flex_none().into_any_element(),
                        None => icon("bell", 24.0, ui::DIM).into_any_element(),
                    })
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_xs().text_color(rgb(ui::DIM)).child(n.app_name.clone()))
                            .child(div().text_sm().font_weight(gpui::FontWeight::MEDIUM).truncate().child(n.title.clone()))
                            .child(div().text_sm().text_color(rgb(0xc8c9d0)).truncate().child(n.text.clone())),
                    )
                    // Opens it on the phone, and shows the phone.
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let key = key.clone();
                        this.run("", move |core, serial| core.open_notification(serial, key).map(|_| ()), cx);
                        this.mirror(cx);
                    })),
            );
        }
        div()
            .flex()
            .gap_4()
            .items_start()
            .child(div().flex_1().min_w_0().flex().flex_col().gap_4().child(details).child(actions))
            .child(div().flex_1().min_w_0().child(notes))
            .into_any_element()
    }

    fn apps(&self, page: &PhonePage, cx: &mut Context<Self>) -> AnyElement {
        let apps = match &page.apps {
            None => return div().text_sm().text_color(rgb(ui::DIM)).child("Reading the phone's apps…").into_any_element(),
            Some(Err(e)) => return div().text_sm().text_color(rgb(ui::DANGER)).child(e.clone()).into_any_element(),
            Some(Ok(apps)) => apps,
        };
        let mut grid = div().flex().flex_wrap().gap_2();
        for app in apps.iter().filter(|a| page.show_system || !a.system) {
            let picked = page.picked_app.as_deref() == Some(app.package.as_str());
            let (package, chosen) = (app.package.clone(), app.clone());
            grid = grid.child(
                div()
                    .id(SharedString::from(format!("app-{}", app.package)))
                    .w(px(104.0))
                    .p_2()
                    .rounded_2xl()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .when(picked, |d| d.bg(rgb(ui::SELECTED)))
                    .hover(|s| s.bg(rgb(ui::ROW_HOVER)))
                    .child(match &app.icon_path {
                        Some(path) => img(PathBuf::from(path)).size(px(48.0)).object_fit(gpui::ObjectFit::Contain).into_any_element(),
                        None => ui::app_icon("android", 48.0, 0x2f4a33, 0xc4eed0).into_any_element(),
                    })
                    .child(div().w_full().text_xs().text_center().truncate().child(app.name.clone()))
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        if event.click_count() >= 2 {
                            this.open_app(&chosen, cx);
                        } else if let Some(page) = this.current.as_mut() {
                            page.picked_app = Some(package.clone());
                        }
                        cx.notify();
                    })),
            );
        }
        let bar = page.picked_app.clone().and_then(|package| apps.iter().find(|a| a.package == package).cloned()).map(|app| {
            let act = |id: &'static str, label: &'static str, action: &'static str, ask: bool| {
                let package = app.package.clone();
                button(id, label).on_click(cx.listener(move |this, _, _, cx| {
                    if ask {
                        if let Some(page) = this.current.as_mut() {
                            page.confirm = Some((action, package.clone()));
                        }
                        cx.notify();
                    } else {
                        this.app_action(action, package.clone(), cx);
                    }
                }))
            };
            let open = app.clone();
            div()
                .flex()
                .items_center()
                .gap_2()
                .p_2()
                .rounded_full()
                .bg(rgb(ui::PANEL))
                .child(div().px_2().flex_1().min_w_0().text_sm().truncate().child(format!("{} · {}", app.name, app.package)))
                .child(filled_button("app-open", "Open in window", false).on_click(cx.listener(move |this, _, _, cx| this.open_app(&open, cx))))
                .child(act("app-info", "App info on phone", "info", false))
                .child(act("app-stop", "Force stop", "stop", false))
                .child(act("app-clear", "Clear data…", "clear", true))
                .when(!app.system, |d| d.child(act("app-uninstall", "Uninstall…", "uninstall", true)))
        });
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div().flex().items_center().gap_2().child(div().flex_1().text_sm().text_color(rgb(ui::DIM)).child("Double-click an app to open it in a window of its own.")).child(
                    button("toggle-system", if page.show_system { "Hide system apps" } else { "Show system apps" }).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(page) = this.current.as_mut() {
                            page.show_system = !page.show_system;
                        }
                        cx.notify();
                    })),
                ),
            )
            .children(bar)
            .child(grid)
            .into_any_element()
    }

    fn photos(&self, page: &PhonePage, cx: &mut Context<Self>) -> AnyElement {
        let photos = match &page.photos {
            None => return div().text_sm().text_color(rgb(ui::DIM)).child("Reading recent photos…").into_any_element(),
            Some(Err(e)) => return div().text_sm().text_color(rgb(ui::DANGER)).child(e.clone()).into_any_element(),
            Some(Ok(p)) if p.is_empty() => return div().text_sm().text_color(rgb(ui::DIM)).child("No photos on the phone.").into_any_element(),
            Some(Ok(p)) => p,
        };
        let mut grid = div().flex().flex_wrap().gap_2();
        for (i, photo) in photos.iter().enumerate() {
            let path = photo.file.path.clone();
            grid = grid.child(
                div()
                    .id(("photo", i))
                    .size(px(150.0))
                    .rounded_xl()
                    .overflow_hidden()
                    .bg(rgb(ui::PANEL))
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.85))
                    .children(photo.thumbnail_path.as_ref().map(|t| img(PathBuf::from(t)).size_full().object_fit(gpui::ObjectFit::Cover)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Fetch it, then show it in Preview.
                        let Some(serial) = this.current.as_ref().map(|c| c.serial.clone()) else { return };
                        let (core, path) = (this.core.clone(), path.clone());
                        let dir = std::env::temp_dir().join("tether-photos");
                        cx.spawn(async move |this, cx| {
                            let _ = std::fs::create_dir_all(&dir);
                            let got = cx.background_executor().spawn(async move { core.download_file(serial, path, dir.to_string_lossy().into()) }).await;
                            let _ = this.update(cx, |this, cx| match got {
                                Ok(local) => desktop::open_preview_window(PathBuf::from(local), Vec::new(), cx),
                                Err(e) => this.show_notice(e.to_string(), cx),
                            });
                        })
                        .detach();
                    })),
            );
        }
        grid.into_any_element()
    }

    fn phone_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(page) = &self.current else {
            let message = match self.selected.as_ref().and_then(|s| self.devices.iter().find(|d| &d.serial == s)) {
                Some(d) if d.state == "unauthorized" => format!("Tap Allow on {}'s “Allow USB debugging?” prompt.", d.label),
                Some(d) => format!("{} is {}.", d.label, d.state),
                None => "Connect a phone: turn on USB debugging (Settings → About phone, tap Build number 7 times, then Developer options → USB debugging) and plug it in, or pair over Wi-Fi.".into(),
            };
            return div().size_full().flex().flex_col().items_center().justify_center().gap_4().p_8().child(ui::app_icon("phone", 72.0, 0x284777, 0xd6e3ff)).child(div().max_w(px(460.0)).text_sm().text_center().text_color(rgb(ui::DIM)).child(message)).into_any_element();
        };
        let name = self.device_name(cx);
        let wireless = self.devices.iter().find(|d| d.serial == page.serial).is_some_and(|d| d.wireless);
        let battery = page.phone.read(cx).info.as_ref().map(|i| format!("{}% battery · Android {}", i.battery, i.android)).unwrap_or_default();
        let header = div()
            .flex()
            .items_center()
            .gap_3()
            .child(ui::app_icon("phone", 48.0, 0x284777, 0xd6e3ff))
            .child(div().flex_1().min_w_0().flex().flex_col().child(div().text_xl().font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(name)).child(div().text_sm().text_color(rgb(ui::DIM)).child(battery)))
            .when(!wireless, |d| d.child(button("wireless", "Go wireless").child(icon("wifi", 15.0, 0xdae2f9)).on_click(cx.listener(|this, _, _, cx| this.go_wireless(cx)))))
            .child(button("mirror", "Mirror screen").child(icon("phone", 15.0, 0xdae2f9)).on_click(cx.listener(|this, _, _, cx| this.mirror(cx))))
            .child(filled_button("desktop", "Open Desktop", false).child(icon("monitor", 15.0, ui::ON_ACCENT)).on_click(cx.listener(|this, _, _, cx| this.open_desktop(cx))));
        let mut tabs = div().flex().gap_1().p_1().rounded_full().bg(rgb(ui::PANEL));
        for (tab, glyph, label) in TABS {
            let on = page.tab == tab;
            tabs = tabs.child(
                div()
                    .id(label)
                    .px_4()
                    .py_1p5()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .text_sm()
                    .bg(rgb(if on { ui::SELECTED } else { ui::PANEL }))
                    .hover(|s| s.bg(rgb(if on { ui::SELECTED } else { ui::ROW_HOVER })))
                    .child(icon(glyph, 15.0, if on { ui::ACCENT } else { ui::DIM }))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.show_tab(tab, cx))),
            );
        }
        let body: AnyElement = match page.tab {
            Tab::Overview => div().id("overview").size_full().overflow_y_scroll().child(self.overview(page, cx)).into_any_element(),
            Tab::Apps => div().id("apps").size_full().overflow_y_scroll().child(self.apps(page, cx)).into_any_element(),
            Tab::Photos => div().id("photos").size_full().overflow_y_scroll().child(self.photos(page, cx)).into_any_element(),
            Tab::Files => div().size_full().rounded_3xl().overflow_hidden().bg(rgb(ui::WINDOW)).child(page.files.clone()).into_any_element(),
            Tab::Settings => div().size_full().rounded_3xl().overflow_hidden().bg(rgb(ui::WINDOW)).child(page.settings.clone()).into_any_element(),
        };
        div().size_full().p_5().flex().flex_col().gap_4().child(header).child(tabs).child(div().flex_1().min_h_0().child(body)).into_any_element()
    }

    fn field_box(&self, field: Field, label: &'static str, hint: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.field == field;
        let text = self.fields[field as usize].clone();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(rgb(ui::DIM)).child(label))
            .child(
                div()
                    .id(label)
                    .px_3()
                    .py_2()
                    .rounded_xl()
                    .bg(rgb(0x202125))
                    .border_1()
                    .border_color(rgb(if focused { ui::ACCENT } else { ui::BORDER }))
                    .text_sm()
                    .cursor_text()
                    .child(if text.is_empty() && !focused { div().text_color(rgb(0x6f717a)).child(hint) } else { div().child(format!("{text}{}", if focused { "▏" } else { "" })) })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.field = field;
                        window.focus(&this.focus, cx);
                        cx.notify();
                    })),
            )
    }

    fn pair_page(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .size_full()
            .p_8()
            .flex()
            .flex_col()
            .gap_4()
            .max_w(px(560.0))
            .child(div().text_xl().font_weight(gpui::FontWeight::SEMIBOLD).child("Pair over Wi-Fi"))
            .child(div().text_sm().text_color(rgb(ui::DIM)).child("On the phone, open Developer options → Wireless debugging → Pair device with pairing code. Enter the address and code it shows, and the address under “IP address & Port” to connect. A phone paired before only needs that last one."))
            .child(self.field_box(Field::PairAddress, "Pairing address", "192.168.1.20:37123", cx))
            .child(self.field_box(Field::Code, "Pairing code", "123456", cx))
            .child(self.field_box(Field::Connect, "Connect to", "192.168.1.20:41234", cx))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(filled_button("pair-go", if self.pairing { "Pairing…" } else { "Pair and connect" }, false).on_click(cx.listener(|this, _, _, cx| this.pair(cx))))
                    .child(button("pair-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                        this.page = Page::Phone;
                        cx.notify();
                    }))),
            )
            .into_any_element()
    }

    fn tether_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let adb = self.adb_choices(Self::card("adb").child(div().text_sm().text_color(rgb(ui::DIM)).child("Which adb Tether talks to phones with.")), cx);
        self.tether_cards(adb, cx)
    }

    /// The adbs found on this computer, to pick one, added to `adb`.
    fn adb_choices(&self, mut adb: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        let config = self.core.config();
        let choices = std::iter::once(("auto".to_string(), "Automatic".to_string())).chain(self.adb.iter().map(|c| (c.source.clone(), format!("{} · {}", c.source, c.path))));
        for (i, (value, label)) in choices.enumerate() {
            let on = config.adb == value;
            adb = adb.child(
                div()
                    .id(("adb", i))
                    .px_3()
                    .py_2()
                    .rounded_xl()
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .text_sm()
                    .hover(|s| s.bg(rgb(ui::ROW_HOVER)))
                    .child(icon(if on { "check" } else { "cable" }, 16.0, if on { ui::ACCENT } else { ui::DIM }))
                    .child(div().truncate().child(label))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_adb(value.clone(), cx))),
            );
        }
        adb
    }

    fn tether_cards(&self, adb: gpui::Div, cx: &mut Context<Self>) -> AnyElement {
        let adb = adb.child(div().child(button("restart-adb", "Restart adb").on_click(cx.listener(|this, _, _, cx| {
            let core = this.core.clone();
            this.show_notice("Restarting adb…".into(), cx);
            cx.spawn(async move |this, cx| {
                let result = cx.background_executor().spawn(async move { core.restart_adb() }).await;
                let _ = this.update(cx, |this, cx| this.show_notice(result.map(|_| "adb restarted".to_string()).unwrap_or_else(|e| e.to_string()), cx));
            })
            .detach();
        }))));
        let scrcpy = Self::card("scrcpy")
            .child(Self::row("In use", self.core.scrcpy_path().unwrap_or_else(|| "Not installed".into())))
            .child(Self::row("Works with", format!("scrcpy {SERVER_VERSION}")))
            .children(self.download_error.clone().map(|e| div().text_sm().text_color(rgb(ui::DANGER)).child(e)))
            .child(div().child(button("redownload", if self.downloading { "Downloading…".to_string() } else { format!("Download scrcpy {SERVER_VERSION} again") }).on_click(cx.listener(|this, _, _, cx| this.download_scrcpy(cx)))));
        let about = Self::card("About Tether")
            .child(Self::row("Version", env!("CARGO_PKG_VERSION").to_string()))
            .child(Self::row("Folder", self.data_dir.to_string_lossy().into_owned()))
            .child(div().child(button("setup-again", "Show the setup again").on_click(cx.listener(|this, _, _, cx| this.start_setup(cx)))));
        div()
            .id("tether-settings")
            .size_full()
            .overflow_y_scroll()
            .p_8()
            .flex()
            .flex_col()
            .gap_4()
            .max_w(px(720.0))
            .child(div().text_xl().font_weight(gpui::FontWeight::SEMIBOLD).child("Tether settings"))
            .child(adb)
            .child(scrcpy)
            .child(about)
            .into_any_element()
    }

    /// The first-run walkthrough: get scrcpy, pick an adb, connect a phone.
    fn setup_page(&self, step: Step, cx: &mut Context<Self>) -> AnyElement {
        let mut dots = div().flex().gap_2();
        for s in STEPS {
            dots = dots.child(div().w(px(36.0)).h(px(5.0)).rounded_full().bg(rgb(if s <= step { ui::ACCENT } else { ui::TONAL })));
        }
        let (glyph, title, text) = match step {
            Step::Scrcpy => ("download", "Get scrcpy", "Tether shows your phone with scrcpy's server. It's free and open source, and nothing is installed on the phone."),
            Step::Adb => ("cable", "Choose adb", "adb is how this computer talks to the phone. If you use Android Studio, sharing its adb avoids conflicts."),
            Step::Connect => ("phone", "Connect your phone", "You can skip this and connect, or pair over Wi-Fi, later."),
        };
        let good = |text: String| div().flex().items_center().justify_center().gap_2().text_sm().child(icon("check", 18.0, 0x8bd88f)).child(text);
        let waiting = |text: String| div().text_sm().text_center().text_color(rgb(ui::DIM)).child(text);
        let body: AnyElement = match step {
            Step::Scrcpy => {
                let problem = self.download_error.clone().or_else(|| self.scrcpy_problem.clone());
                if self.downloading {
                    waiting(format!("Downloading scrcpy {SERVER_VERSION}…")).into_any_element()
                } else if let Some(problem) = problem {
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_3()
                        .child(div().text_sm().text_center().text_color(rgb(ui::DANGER)).child(problem))
                        .child(button("setup-download", format!("Download scrcpy {SERVER_VERSION}")).on_click(cx.listener(|this, _, _, cx| this.download_scrcpy(cx))))
                        .into_any_element()
                } else {
                    good(format!("scrcpy {SERVER_VERSION} is ready")).into_any_element()
                }
            }
            Step::Adb => {
                let list = self.adb_choices(div().flex().flex_col().gap_1(), cx);
                if self.adb.is_empty() {
                    list.child(waiting("No adb was found. Go back and download scrcpy, which comes with one.".into())).into_any_element()
                } else {
                    list.into_any_element()
                }
            }
            Step::Connect => {
                let numbered = |n: &'static str, text: &'static str| {
                    div()
                        .flex()
                        .gap_3()
                        .text_sm()
                        .child(div().size(px(22.0)).flex_none().rounded_full().bg(rgb(ui::SELECTED)).flex().items_center().justify_center().text_xs().child(n))
                        .child(div().flex_1().min_w_0().child(text))
                };
                let status = if let Some(d) = self.devices.iter().find(|d| d.state == "device") {
                    good(format!("{} is connected", d.label))
                } else if let Some(d) = self.devices.first() {
                    waiting(format!("Found {}. Tap Allow on the phone.", d.label))
                } else {
                    waiting("Waiting for a phone…".into())
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(numbered("1", "On the phone, open Settings → About phone and tap Build number 7 times."))
                    .child(numbered("2", "Go to Settings → System → Developer options and turn on USB debugging."))
                    .child(numbered("3", "Plug the phone in and tap Allow on the “Allow USB debugging?” prompt."))
                    .child(div().pt_2().child(status))
                    .into_any_element()
            }
        };
        let blocked = step == Step::Scrcpy && (self.downloading || self.scrcpy_problem.is_some());
        let left = match step {
            Step::Scrcpy => button("setup-own", "Use my own scrcpy…").on_click(cx.listener(|this, _, _, cx| this.choose_scrcpy(cx))),
            Step::Adb => button("setup-back", "Back").on_click(cx.listener(|this, _, _, cx| this.show_step(Step::Scrcpy, cx))),
            Step::Connect => button("setup-back", "Back").on_click(cx.listener(|this, _, _, cx| this.show_step(Step::Adb, cx))),
        };
        let next = match step {
            Step::Connect => filled_button("setup-next", "Finish", false).on_click(cx.listener(|this, _, _, cx| this.finish_setup(Page::Phone, cx))),
            _ => filled_button("setup-next", "Continue", false)
                .when(blocked, |b| b.opacity(0.4))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !blocked {
                        this.show_step(if step == Step::Scrcpy { Step::Adb } else { Step::Connect }, cx);
                    }
                })),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_6()
            .p_8()
            .child(dots)
            .child(
                div()
                    .w_full()
                    .max_w(px(540.0))
                    .p_8()
                    .rounded_3xl()
                    .bg(rgb(ui::PANEL))
                    .flex()
                    .flex_col()
                    .gap_5()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_3()
                            .child(ui::app_icon(glyph, 64.0, 0x284777, 0xd6e3ff))
                            .child(div().text_2xl().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
                            .child(div().text_sm().text_center().text_color(rgb(ui::DIM)).child(text)),
                    )
                    .child(body)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(left)
                            .child(div().flex_1())
                            .when(step == Step::Connect, |d| {
                                d.child(button("setup-pair", "Pair over Wi-Fi").on_click(cx.listener(|this, _, window, cx| {
                                    this.field = Field::PairAddress;
                                    window.focus(&this.focus, cx);
                                    this.finish_setup(Page::Pair, cx);
                                })))
                            })
                            .child(next),
                    ),
            )
            .into_any_element()
    }

    fn confirm_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (action, package) = self.current.as_ref()?.confirm.clone()?;
        let (title, text, yes) = match action {
            "clear" => ("Clear this app's data?", format!("Everything {package} keeps on the phone (accounts, settings, files) is deleted. This can't be undone."), "Clear data"),
            "uninstall" => ("Uninstall this app?", format!("{package} and its data are removed from the phone."), "Uninstall"),
            _ => ("Restart the phone?", "It disconnects for a minute while it restarts.".to_string(), "Restart"),
        };
        let cancel = cx.listener(|this, _, _, cx| {
            if let Some(page) = this.current.as_mut() {
                page.confirm = None;
            }
            cx.notify();
        });
        Some(
            div()
                .absolute()
                .inset_0()
                .bg(gpui::rgba(0x00000088))
                .flex()
                .items_center()
                .justify_center()
                .occlude()
                .child(
                    div()
                        .w(px(420.0))
                        .p_6()
                        .rounded_3xl()
                        .bg(rgb(ui::PANEL))
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(div().text_lg().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
                        .child(div().text_sm().text_color(rgb(ui::DIM)).child(text))
                        .child(
                            div().flex().justify_end().gap_2().child(button("confirm-no", "Cancel").on_click(cancel)).child(filled_button("confirm-yes", yes, true).on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(page) = this.current.as_mut() {
                                    page.confirm = None;
                                }
                                if action == "reboot" {
                                    this.run("Restarting the phone", |core, serial| core.reboot(serial, RebootMode::Normal), cx);
                                } else {
                                    this.app_action(action, package.clone(), cx);
                                }
                            }))),
                        ),
                )
                .into_any_element(),
        )
    }
}

impl Render for Home {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let main: AnyElement = if let Some(step) = self.setup {
            self.setup_page(step, cx)
        } else if let Some(problem) = self.scrcpy_problem.clone().filter(|_| self.page != Page::Tether) {
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_4()
                .child(ui::app_icon("download", 64.0, 0x284777, 0xd6e3ff))
                .child(div().text_xl().child(format!("Tether needs scrcpy {SERVER_VERSION}")))
                .child(div().text_sm().text_color(rgb(ui::DIM)).child(problem))
                .child(div().text_sm().text_color(rgb(ui::DIM)).child("It shows and controls the phone. Tether can download it for you."))
                .children(self.download_error.clone().map(|e| div().text_sm().text_color(rgb(ui::DANGER)).child(e)))
                .child(filled_button("download", if self.downloading { "Downloading…" } else { "Download scrcpy" }, false).on_click(cx.listener(|this, _, _, cx| this.download_scrcpy(cx))))
                .into_any_element()
        } else {
            match self.page {
                Page::Phone => self.phone_page(cx),
                Page::Pair => self.pair_page(cx),
                Page::Tether => self.tether_page(cx),
            }
        };
        div()
            .size_full()
            .relative()
            .flex()
            .bg(rgb(ui::WINDOW))
            .text_color(rgb(ui::TEXT))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .when(self.setup.is_none(), |d| d.child(self.sidebar(cx)))
            .child(div().flex_1().min_w_0().h_full().child(main))
            .children(self.notice.clone().map(|text| {
                div().absolute().bottom(px(20.0)).left_0().right_0().flex().justify_center().child(div().px_4().py_2p5().rounded_2xl().bg(rgb(0xe3e2e6)).text_color(rgb(0x1b1b1f)).text_sm().shadow_lg().child(text))
            }))
            .children(self.confirm_dialog(cx))
    }
}
