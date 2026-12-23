//! The desktop's Settings app: the phone's network, display and sound settings and tools, the
//! desktop's own options, the connection (and Tether Buddy), and the phone's details.

use std::sync::atomic::Ordering;

use gpui::{div, prelude::*, px, rgb, Context, Entity, EventEmitter, PathPromptOptions, SharedString, Window};
use tether_core::{device_capabilities, AdbStatus, BuddyState, Core, QuickToggle, RebootMode, VolumeStream};

use crate::phone::{Level, Phone};
use crate::ui::{self, button, filled_button, icon};
use crate::video;

/// Desktop wallpapers: two gradient stops and the angle.
pub const WALLPAPERS: [(&str, u32, u32); 5] = [
    ("Dusk", 0x1d2b64, 0x6a3093),
    ("Forest", 0x0f2f2a, 0x2e6b4f),
    ("Ocean", 0x0b1e3a, 0x1f6f9e),
    ("Ember", 0x2b1010, 0x8a3b1f),
    ("Graphite", 0x17181c, 0x3a3d46),
];

#[derive(Clone, Copy, PartialEq)]
pub enum Section {
    Network,
    Display,
    Sound,
    Tools,
    Desktop,
    Connection,
    About,
    App,
}

const SECTIONS: [(Section, &str, &str, &str); 8] = [
    (Section::Network, "wifi", "Network", "Wi-Fi, Bluetooth, mobile data, location"),
    (Section::Display, "sun", "Display", "Brightness, theme, text size, screen timeout"),
    (Section::Sound, "volume", "Sound", "Volumes and Do Not Disturb"),
    (Section::Tools, "phone", "Phone tools", "Screenshots, clipboard, apps, restart"),
    (Section::Desktop, "palette", "Desktop", "Wallpaper, video decoding, shortcuts"),
    (Section::Connection, "cable", "Connection", "adb, how the phone is connected, Tether Buddy"),
    (Section::About, "info", "About phone", "Model, battery, storage"),
    (Section::App, "laptop", "About Tether", "Version, what it uses, credits"),
];

pub enum SettingsEvent {
    Wallpaper(usize),
    /// The software-decoding switch changed (saved by the desktop).
    Decoding,
    /// Whether to reopen the last session's windows.
    Reopen(bool),
}

impl EventEmitter<SettingsEvent> for SettingsView {}

pub struct SettingsView {
    phone: Entity<Phone>,
    section: Section,
    adb: Option<AdbStatus>,
    wallpaper: usize,
    /// The desktop's "reopen windows" switch; None outside the desktop, which has no such setting.
    reopen: Option<bool>,
    status: Option<String>,
    confirm_reboot: bool,
}

impl SettingsView {
    pub fn new(phone: Entity<Phone>, section: Section, wallpaper: usize, reopen: Option<bool>, cx: &mut Context<Self>) -> Self {
        cx.observe(&phone, |_, _, cx| cx.notify()).detach();
        phone.update(cx, |phone, cx| phone.refresh_quick(cx));
        let mut view = SettingsView { phone, section, adb: None, wallpaper, reopen, status: None, confirm_reboot: false };
        view.refresh(cx);
        view
    }

    pub fn show(&mut self, section: Section, cx: &mut Context<Self>) {
        self.section = section;
        self.confirm_reboot = false;
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let core = self.phone.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let adb = cx.background_executor().spawn(async move { core.adb_status() }).await;
            let _ = this.update(cx, |this, cx| {
                this.adb = Some(adb);
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs a phone command off the UI, then shows its result and refreshes.
    fn run(&mut self, doing: &str, done: &'static str, work: impl FnOnce(&Core, String) -> Result<(), String> + Send + 'static, cx: &mut Context<Self>) {
        self.status = Some(doing.to_string());
        let (core, serial) = { let phone = self.phone.read(cx); (phone.core.clone(), phone.serial.clone()) };
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { work(&core, serial) }).await;
            let _ = this.update(cx, |this, cx| {
                this.status = Some(match result {
                    Ok(()) => done.to_string(),
                    Err(e) => e,
                });
                this.refresh(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn toggle(&mut self, toggle: QuickToggle, cx: &mut Context<Self>) {
        self.phone.update(cx, |phone, cx| phone.toggle(toggle, cx));
    }

    /// A switch row for a quick setting.
    #[allow(clippy::too_many_arguments)]
    fn switch_row(&self, id: &'static str, glyph: &'static str, title: &'static str, detail: &'static str, toggle: QuickToggle, on: bool, available: bool, cx: &mut Context<Self>) -> impl IntoElement {
        row(glyph, title, if available { detail } else { "Needs a newer Android" })
            .id(id)
            .when(available, |d| d.cursor_pointer().hover(|s| s.bg(rgb(ui::ROW_HOVER))).on_click(cx.listener(move |this, _, _, cx| this.toggle(toggle, cx))))
            .when(!available, |d| d.opacity(0.5))
            .child(ui::switch(on))
    }

    fn slider_row(&self, id: &'static str, glyph: &'static str, title: &'static str, level: Level, cx: &mut Context<Self>) -> impl IntoElement {
        let phone = self.phone.read(cx);
        let value = phone.level(level);
        let detail = match level {
            Level::Brightness => format!("{:.0}%", value * 100.0),
            Level::Volume(stream) => phone.quick.as_ref().and_then(|q| q.volumes.iter().find(|v| v.stream == stream)).map(|v| format!("{} of {}", v.level, v.max)).unwrap_or_default(),
        };
        let entity = self.phone.clone();
        row(glyph, title, detail).child(div().w(px(260.0)).flex().child(ui::slider(id, value, true, move |fraction, _, cx| entity.update(cx, |p, cx| p.set_level(level, fraction, cx)))))
    }

    fn loading() -> gpui::AnyElement {
        group("Reading the phone's settings").child(note("Loading…")).into_any_element()
    }

    fn network(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(q) = self.phone.read(cx).quick.clone() else { return Self::loading() };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                group("Connections")
                    .child(self.switch_row("wifi", "wifi", "Wi-Fi", "Connect to wireless networks", QuickToggle::Wifi, q.wifi, true, cx))
                    .child(self.switch_row("bluetooth", "bluetooth", "Bluetooth", "Headphones, watches and other devices", QuickToggle::Bluetooth, q.bluetooth, true, cx))
                    .child(self.switch_row("data", "signal", "Mobile data", "Use the SIM's data connection", QuickToggle::MobileData, q.mobile_data, true, cx))
                    .child(self.switch_row("airplane", "airplane", "Airplane mode", "Turn off all radios", QuickToggle::Airplane, q.airplane, true, cx)),
            )
            .child(group("Location").child(self.switch_row("location", "location", "Use location", "Let apps find where the phone is", QuickToggle::Location, q.location, true, cx)))
            .child(note("Over Wi-Fi debugging, turning off Wi-Fi or turning on airplane mode disconnects Tether."))
            .into_any_element()
    }

    fn display(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let phone = self.phone.read(cx);
        let Some(q) = phone.quick.clone() else { return Self::loading() };
        let caps = phone.info.as_ref().map(|i| device_capabilities(i.sdk));
        let timeouts: [(&str, u32); 7] = [("15 s", 15), ("30 s", 30), ("1 min", 60), ("2 min", 120), ("5 min", 300), ("10 min", 600), ("30 min", 1800)];
        let fonts: [(&str, u32); 5] = [("Smaller", 85), ("Default", 100), ("Large", 115), ("Larger", 130), ("Largest", 150)];
        let speeds: [(&str, u32); 4] = [("Off", 0), ("Fast", 50), ("Normal", 100), ("Slow", 150)];
        let entity = self.phone.clone();
        let (font_now, speed_now) = ((q.font_scale * 100.0).round() as u32, (q.animation_scale * 100.0).round() as u32);
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                group("Brightness")
                    .child(self.slider_row("brightness", "sun", "Brightness", Level::Brightness, cx))
                    .child(self.switch_row("auto-brightness", "tune", "Adaptive brightness", "Follow the light around the phone", QuickToggle::AutoBrightness, q.auto_brightness, true, cx)),
            )
            .child(
                group("Look")
                    .child(self.switch_row("dark", "moon", "Dark theme", "The phone's system-wide dark theme", QuickToggle::DarkMode, q.dark_mode, caps.is_none_or(|c| c.dark_mode), cx))
                    .child(self.switch_row("rotate", "rotate", "Auto-rotate", "Turn the screen with the phone", QuickToggle::AutoRotate, q.auto_rotate, true, cx))
                    .child(row("text_size", "Text size", "Apps change size as they redraw").child(ui::choices("font", &fonts, fonts.iter().map(|f| f.1).min_by_key(|f| f.abs_diff(font_now)), {
                        let entity = entity.clone();
                        move |value, _, cx| entity.update(cx, |p, cx| p.set_font_scale(value as f32 / 100.0, cx))
                    })))
                    .child(row("speed", "Animations", "How fast windows and transitions move").child(ui::choices("speed", &speeds, speeds.iter().map(|s| s.1).min_by_key(|s| s.abs_diff(speed_now)), {
                        let entity = entity.clone();
                        move |value, _, cx| entity.update(cx, |p, cx| p.set_animation_scale(value as f32 / 100.0, cx))
                    }))),
            )
            .child(
                group("Screen")
                    .child(row("timer", "Screen timeout", "Turn the screen off after").child(ui::choices("timeout", &timeouts, timeouts.iter().map(|t| t.1).find(|t| *t == q.screen_timeout_seconds), {
                        let entity = entity.clone();
                        move |value, _, cx| entity.update(cx, |p, cx| p.set_screen_timeout(value, cx))
                    })))
                    .child(self.switch_row("awake", "coffee", "Stay awake", "Keep the screen on while charging", QuickToggle::StayAwake, q.stay_awake, true, cx))
                    .child(self.switch_row("saver", "battery_saver", "Battery saver", "Limit background work to save battery", QuickToggle::BatterySaver, q.battery_saver, true, cx))
                    .child(self.switch_row("touches", "touch", "Show taps", "Show where the screen is touched (handy for recordings)", QuickToggle::ShowTouches, q.show_touches, true, cx)),
            )
            .into_any_element()
    }

    fn sound(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let phone = self.phone.read(cx);
        let Some(q) = phone.quick.clone() else { return Self::loading() };
        let caps = phone.info.as_ref().map(|i| device_capabilities(i.sdk));
        let mut volumes = group("Volume");
        for (id, glyph, title, stream) in [
            ("vol-media", "music", "Media", VolumeStream::Media),
            ("vol-ring", "ring", "Ring", VolumeStream::Ring),
            ("vol-notification", "bell", "Notifications", VolumeStream::Notification),
            ("vol-alarm", "alarm", "Alarms", VolumeStream::Alarm),
        ] {
            if q.volumes.iter().any(|v| v.stream == stream) {
                volumes = volumes.child(self.slider_row(id, glyph, title, Level::Volume(stream), cx));
            }
        }
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(volumes)
            .child(group("Interruptions").child(self.switch_row("dnd", "dnd", "Do Not Disturb", "Silence calls and notifications", QuickToggle::DoNotDisturb, q.do_not_disturb, caps.is_none_or(|c| c.do_not_disturb), cx)))
            .into_any_element()
    }

    fn nav(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut nav = div().w(px(230.0)).flex_none().flex().flex_col().gap_1().p_3().border_r_1().border_color(rgb(ui::BORDER));
        nav = nav.child(div().px_3().pb_2().text_xl().child("Settings"));
        for (i, (section, glyph, title, _)) in SECTIONS.into_iter().enumerate() {
            let here = self.section == section;
            nav = nav.child(
                div()
                    .id(("section", i))
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2p5()
                    .rounded_full()
                    .text_sm()
                    .cursor_pointer()
                    .when(here, |d| d.bg(rgb(ui::SELECTED)).font_weight(gpui::FontWeight::MEDIUM))
                    .when(!here, |d| d.hover(|s| s.bg(rgb(ui::ROW_HOVER))))
                    .child(icon(glyph, 20.0, if here { ui::ACCENT } else { ui::DIM }))
                    .child(title)
                    .on_click(cx.listener(move |this, _, _, cx| this.show(section, cx))),
            );
        }
        nav
    }

    fn tools(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tools = group("Tools")
            .child(action_row("screenshot", "screenshot", "Screenshot", "Saved to the Desktop folder", "Take").on_click(cx.listener(|this, _, _, cx| {
                let path = crate::files::home().join("Desktop").join(format!("Phone {}.png", chrono::Local::now().format("%Y-%m-%d at %H.%M.%S")));
                this.run("Taking a screenshot…", "Saved a screenshot to the Desktop", move |core, serial| core.screenshot(serial, path.to_string_lossy().into()).map_err(|e| e.to_string()), cx);
            })))
            .child(action_row("get-clipboard", "clipboard", "Phone clipboard", "Copy what the phone copied to this computer", "Copy here").on_click(cx.listener(|this, _, _, cx| {
                let (core, serial) = { let phone = this.phone.read(cx); (phone.core.clone(), phone.serial.clone()) };
                this.status = Some("Reading the phone's clipboard…".into());
                cx.spawn(async move |this, cx| {
                    let text = cx.background_executor().spawn(async move { core.phone_clipboard(serial) }).await;
                    let _ = this.update(cx, |this, cx| {
                        this.status = Some(match text {
                            Ok(Some(text)) => {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                                "Copied the phone's clipboard".into()
                            }
                            Ok(None) => "The phone's clipboard is empty (or Android didn't share it)".into(),
                            Err(e) => e.to_string(),
                        });
                        cx.notify();
                    });
                })
                .detach();
                cx.notify();
            })))
            .child(action_row("send-clipboard", "upload", "Send clipboard", "Put this computer's copied text on the phone", "Send").on_click(cx.listener(|this, _, _, cx| {
                match cx.read_from_clipboard().and_then(|item| item.text()) {
                    Some(text) => this.run("Sending…", "Sent to the phone's clipboard", move |core, serial| core.set_phone_clipboard(serial, text).map_err(|e| e.to_string()), cx),
                    None => {
                        this.status = Some("Nothing to send: copy some text first".into());
                        cx.notify();
                    }
                }
            })))
            .child(action_row("install", "android", "Install an app", "From an APK file on this computer", "Choose…").on_click(cx.listener(|_, _, _, cx| {
                let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Install".into()) });
                cx.spawn(async move |this, cx| {
                    if let Ok(Ok(Some(paths))) = picked.await {
                        if let Some(path) = paths.into_iter().next() {
                            let _ = this.update(cx, |this, cx| {
                                let path = path.to_string_lossy().into_owned();
                                this.run("Installing…", "Installed", move |core, serial| core.install_apk(serial, path).map_err(|e| e.to_string()), cx);
                            });
                        }
                    }
                })
                .detach();
            })))
            .child(if self.confirm_reboot {
                row("power", "Restart the phone?", "Open windows close; Wi-Fi connections may need reconnecting")
                    .child(button("cancel-reboot", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_reboot = false;
                        cx.notify();
                    })))
                    .child(filled_button("confirm-reboot", "Restart", true).on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_reboot = false;
                        this.run("Restarting…", "The phone is restarting", |core, serial| core.reboot(serial, RebootMode::Normal).map_err(|e| e.to_string()), cx);
                    })))
                    .into_any_element()
            } else {
                action_row("reboot", "power", "Restart", "Turn the phone off and on again", "Restart…")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_reboot = true;
                        cx.notify();
                    }))
                    .into_any_element()
            });
        tools
    }

    fn desktop(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut swatches = div().flex().flex_wrap().gap_3().p_3();
        for (i, (name, from, to)) in WALLPAPERS.into_iter().enumerate() {
            let chosen = self.wallpaper == i;
            swatches = swatches.child(
                div()
                    .id(("wallpaper", i))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .child(
                        div()
                            .w(px(96.0))
                            .h(px(60.0))
                            .rounded_xl()
                            .bg(gpui::linear_gradient(135.0, gpui::linear_color_stop(rgb(from), 0.0), gpui::linear_color_stop(rgb(to), 1.0)))
                            .border_2()
                            .border_color(rgb(if chosen { ui::ACCENT } else { ui::BORDER }))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(chosen, |d| d.child(ui::app_icon("check", 26.0, ui::ACCENT, ui::ON_ACCENT))),
                    )
                    .child(div().text_xs().text_color(rgb(if chosen { ui::TEXT } else { ui::DIM })).child(name))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.wallpaper = i;
                        cx.emit(SettingsEvent::Wallpaper(i));
                        cx.notify();
                    })),
            );
        }
        let software = video::SOFTWARE.load(Ordering::Relaxed);
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(group("Wallpaper").child(swatches))
            .children(self.reopen.map(|on| {
                group("Windows").child(
                    row("apps", "Reopen windows", "Start with the windows that were open last time")
                        .id("reopen")
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(ui::ROW_HOVER)))
                        .child(ui::switch(on))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.reopen = Some(!on);
                            cx.emit(SettingsEvent::Reopen(!on));
                            cx.notify();
                        })),
                )
            }))
            .child(
                group("Video").child(
                    row("memory", "Hardware decoding", if cfg!(target_os = "macos") { "Decode on the GPU with VideoToolbox: much less CPU. Applies to windows opened next." } else { "Not built for this system yet: video is decoded in software." })
                        .id("hardware")
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(ui::ROW_HOVER)))
                        .child(ui::switch(!software && cfg!(target_os = "macos")))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            video::SOFTWARE.store(!software, Ordering::Relaxed);
                            cx.emit(SettingsEvent::Decoding);
                            cx.notify();
                        })),
                ),
            )
            .child(
                group("Shortcuts")
                    .child(row("apps", "⌘K", "All apps"))
                    .child(row("folder_outline", "⌘E · ⇧⌘E", "Phone files · this computer's files"))
                    .child(row("settings", "⌘,", "Settings"))
                    .child(row("close", "⌘W · ⌘M", "Close · minimise the front window"))
                    .child(row("nav_back", "Esc", "Back, in a phone window"))
                    .child(row("phone", if cfg!(target_os = "macos") { "Trackpad pinch · ⌥-drag" } else { "Trackpad pinch · Ctrl-drag" }, "Pinch with two fingers, in a phone window")),
            )
    }

    fn connection(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let phone = self.phone.read(cx);
        let (serial, wifi_address, buddy_state) = (phone.serial.clone(), phone.info.as_ref().and_then(|i| i.wifi_address.clone()), phone.buddy);
        let mut adb_group = group("adb");
        match &self.adb {
            None => adb_group = adb_group.child(note("Checking…")),
            Some(adb) => {
                adb_group = adb_group
                    .child(row("cable", "Server", if adb.server { "Running" } else { "Not running" }).child(value(format!("{} device{}", adb.devices, if adb.devices == 1 { "" } else { "s" }))))
                    .child(row("info", "Version", "").child(value(adb.version.clone().unwrap_or_else(|| "Unknown".into()))))
                    .child(row("folder_outline", "Path", "").child(value(adb.path.clone().unwrap_or_else(|| "Not found".into()))));
                if let Some(error) = &adb.error {
                    adb_group = adb_group.child(note(error));
                }
            }
        }
        let wireless = serial.contains(':');
        let this_phone = group("This phone")
            .child(row(if wireless { "wifi" } else { "cable" }, "Connected over", "").child(value(if wireless { "Wi-Fi" } else { "USB" })))
            .child(row("info", "Serial", "").child(value(serial)))
            .children(wifi_address.map(|a| row("wifi", "Wi-Fi address", "").child(value(a))));
        let (state, action) = match buddy_state {
            None => ("Checking…", None),
            Some(BuddyState::Ready) => ("Installed and on: notifications open in their app's window, with their buttons and replies; album art and seeking", None),
            Some(BuddyState::NotInstalled) => ("Not installed. A small companion app that opens notifications properly, adds their buttons and replies, and shows album art", Some("Install")),
            Some(BuddyState::Outdated) => ("An update is ready, with notification buttons, replies and media", Some("Update")),
            Some(BuddyState::Disabled) => ("Installed, but not allowed to read notifications", Some("Turn on")),
        };
        let buddy = group("Tether Buddy").child(row("buddy", "Companion app", state).children(action.map(|label| {
            filled_button("install-buddy", label, false).on_click(cx.listener(|this, _, _, cx| {
                this.status = Some("Installing Tether Buddy… the phone may ask you to allow it".into());
                let task = this.phone.update(cx, |p, cx| p.install_buddy(cx));
                cx.spawn(async move |this, cx| {
                    let result = task.await;
                    let _ = this.update(cx, |this, cx| {
                        this.status = Some(match result {
                            Ok(()) => "Tether Buddy is ready".into(),
                            Err(e) => format!("Couldn't install Tether Buddy: {e}"),
                        });
                        cx.notify();
                    });
                })
                .detach();
                cx.notify();
            }))
        })));
        div().flex().flex_col().gap_4().child(this_phone).child(buddy).child(adb_group)
    }

    fn about(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(info) = self.phone.read(cx).info.clone() else { return div().child(note("Loading…")) };
        let meter = |glyph: &'static str, label: &'static str, used: u64, total: u64| {
            let fraction = if total == 0 { 0.0 } else { used as f32 / total as f32 };
            row(glyph, label, "").child(
                div()
                    .w(px(260.0))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_sm().text_right().child(format!("{} of {}", ui::bytes(used), ui::bytes(total))))
                    .child(div().h(px(6.0)).rounded_full().bg(rgb(0x3a3b42)).child(div().h_full().rounded_full().bg(rgb(ui::ACCENT)).w(gpui::relative(fraction)))),
            )
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .p_4()
                    .rounded_3xl()
                    .bg(rgb(ui::PANEL))
                    .child(ui::app_icon("phone", 64.0, ui::SELECTED, ui::ACCENT))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().text_2xl().child(info.name.clone()))
                            .child(div().text_sm().text_color(rgb(ui::DIM)).child(format!("{} · Android {} (API {})", info.model, info.android, info.sdk))),
                    ),
            )
            .child(
                group("Battery")
                    .child(row(if info.power.starts_with("charging") { "bolt" } else { "battery" }, "Level", "").child(value(format!("{}% · {}", info.battery, info.power))))
                    .child(row("shield", "Health", "").child(value(info.battery_health.clone())))
                    .child(row("thermometer", "Temperature", "").child(value(format!("{:.1} °C", info.battery_temperature)))),
            )
            .child(group("Storage and memory").child(meter("storage", "Storage", info.storage_used, info.storage_total)).child(meter(
                "memory",
                "Memory in use",
                info.memory_total.saturating_sub(info.memory_available),
                info.memory_total,
            )))
            .child(
                group("Hardware and software")
                    .child(row("memory", "Chipset", "").child(value(info.chipset.clone())))
                    .child(row("phone", "Screen", "").child(value(info.screen.clone())))
                    .child(row("shield", "Security update", "").child(value(info.security_patch.clone())))
                    .child(row("timer", "Up for", "").child(value(format!("{} h {} min", info.uptime_seconds / 3600, info.uptime_seconds / 60 % 60)))),
            )
    }
}

impl SettingsView {
    fn app(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let core = self.phone.read(cx).core.clone();
        let scrcpy = core.bundled_scrcpy_version().map(|v| format!("scrcpy {v}")).unwrap_or_else(|| "Not found".into());
        let hardware = cfg!(target_os = "macos") && !video::SOFTWARE.load(Ordering::Relaxed);
        let decoder = if hardware { "VideoToolbox (hardware), OpenH264 if it can't" } else { "OpenH264 (software)" };
        let link = |id: &'static str, glyph: &'static str, title: &'static str, detail: &'static str, url: &'static str| {
            action_row(id, glyph, title, detail, "Open").on_click(move |_, _, cx| cx.open_url(url))
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .p_4()
                    .rounded_3xl()
                    .bg(rgb(ui::PANEL))
                    .child(ui::app_icon("laptop", 64.0, 0x1f4d4a, 0x9cf1e9))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().text_2xl().child("Tether"))
                            .child(div().text_sm().text_color(rgb(ui::DIM)).child(format!("Version {} · a prototype of Tether", env!("CARGO_PKG_VERSION"))))
                            .child(div().text_sm().text_color(rgb(ui::DIM)).child("Your Android phone as a desktop on this computer")),
                    ),
            )
            .child(
                group("Running on")
                    .child(row("phone", "Phone connection", "scrcpy's server, started over adb; nothing installed on the phone").child(value(scrcpy)))
                    .child(row("memory", "Video decoding", "").child(value(decoder)))
                    .child(row("palette", "Drawn with", "").child(value("GPUI")))
                    .child(action_row("data-folder", "folder_outline", "Data folder", "Settings, app icons and downloads, shared with Tether", "Show").on_click(|_, _, cx| cx.reveal_path(&crate::data_dir()))),
            )
            .child(
                group("Project")
                    .child(link("repo", "open", "Source code", "Tether on GitHub (Apache License 2.0)", "https://github.com/MSaudTahir/tether"))
                    .child(link("issues", "info", "Report a problem", "Open an issue on GitHub", "https://github.com/MSaudTahir/tether/issues")),
            )
            .child(
                group("Built on")
                    .child(row("phone", "scrcpy", "Genymobile · Apache License 2.0"))
                    .child(row("palette", "GPUI", "Zed Industries · Apache License 2.0"))
                    .child(row("video", "OpenH264", "Cisco · BSD 2-Clause")),
            )
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (_, _, title, detail) = SECTIONS.iter().find(|s| s.0 == self.section).copied().unwrap_or(SECTIONS[0]);
        let page = match self.section {
            Section::Network => self.network(cx),
            Section::Display => self.display(cx),
            Section::Sound => self.sound(cx),
            Section::Tools => self.tools(cx).into_any_element(),
            Section::Desktop => self.desktop(cx).into_any_element(),
            Section::Connection => self.connection(cx).into_any_element(),
            Section::About => self.about(cx).into_any_element(),
            Section::App => self.app(cx).into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .bg(rgb(ui::WINDOW))
            .text_color(rgb(ui::TEXT))
            .child(self.nav(cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("settings-page")
                            .flex_1()
                            .overflow_y_scroll()
                            .px_6()
                            .py_4()
                            .child(div().text_2xl().child(title))
                            .child(div().pb_4().text_sm().text_color(rgb(ui::DIM)).child(detail))
                            .child(page),
                    )
                    .children(self.status.clone().map(|status| {
                        div().mx_6().mb_3().px_4().py_2().rounded_full().bg(rgb(ui::PANEL)).text_sm().flex().items_center().gap_2().child(icon("info", 16.0, ui::ACCENT)).child(status)
                    })),
            )
    }
}

/// A titled card of rows.
fn group(title: &str) -> gpui::Div {
    div()
        .rounded_3xl()
        .bg(rgb(ui::PANEL))
        .p_1()
        .flex()
        .flex_col()
        .child(div().px_4().pt_3().pb_1().text_sm().text_color(rgb(ui::ACCENT)).font_weight(gpui::FontWeight::MEDIUM).child(title.to_string()))
}

/// A settings row: icon, title and detail; callers add a control on the right.
fn row(glyph: &str, title: impl Into<SharedString>, detail: impl Into<SharedString>) -> gpui::Div {
    let detail: SharedString = detail.into();
    div()
        .flex()
        .items_center()
        .gap_4()
        .px_4()
        .py_3()
        .rounded_2xl()
        .child(icon(glyph, 22.0, ui::DIM))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().text_base().child(title.into()))
                .when(!detail.is_empty(), |d| d.child(div().text_sm().text_color(rgb(ui::DIM)).child(detail))),
        )
}

fn action_row(id: &'static str, glyph: &str, title: &'static str, detail: &'static str, action: &'static str) -> gpui::Stateful<gpui::Div> {
    row(glyph, title, detail).id(id).cursor_pointer().hover(|s| s.bg(rgb(ui::ROW_HOVER))).child(
        div().px_4().py_1p5().rounded_full().border_1().border_color(rgb(0x8f9099)).text_sm().text_color(rgb(ui::ACCENT)).child(action),
    )
}

fn value(text: impl Into<SharedString>) -> gpui::Div {
    div().max_w(px(340.0)).text_sm().text_color(rgb(ui::DIM)).text_right().truncate().child(text.into())
}

fn note(text: &str) -> gpui::Div {
    div().px_4().py_3().text_sm().text_color(rgb(ui::DIM)).child(text.to_string())
}
