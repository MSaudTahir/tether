//! Tether's Desktop mode: the phone as a computer, laid out like Android's desktop mode. A full-width
//! taskbar holds the launcher, pinned and running apps, and on the right what's playing,
//! notifications and the phone's status and clock, which open the notification and quick
//! settings panels. Desktop icons. Apps run in windows of their own, each on its own virtual
//! display on the phone; notifications open in their app's window. Windows are captioned the
//! Android way, and any phone window can pop out into its own window on the computer.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use gpui::{AnimationExt, TaskExt};

use gpui::{
    canvas, div, img, linear_color_stop, linear_gradient, prelude::*, px, rgb, rgba, size, AnyElement, AnyWindowHandle, Bounds,
    ClickEvent, Context, DispatchPhase, Entity, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, SharedString, TitlebarOptions, WeakEntity, Window, WindowBounds, WindowOptions,
};
use serde::{Deserialize, Serialize};
use tether_core::client::NavKey;
use tether_core::{device_capabilities, BuddyState, Core, DeviceApp, MediaAction, PhoneNotification, QuickToggle, VolumeStream};

use crate::files::{FilesView, PreviewFile, Side};
use crate::preview::PreviewView;
use crate::phone::{Level, Phone};
use crate::settings::{Section, SettingsEvent, SettingsView, WALLPAPERS};
use crate::ui::{self, button, icon};
use crate::video::{self, VideoView};

const TASKBAR: f32 = 52.0;
/// The notification and quick settings panels.
const PANEL_WIDTH: f32 = 390.0;
const CAPTION: f32 = 40.0;
/// The frame around a window's content, below and beside it: keeps square content (video can't
/// be clipped to a rounded shape) inside the window's rounded corners.
const FRAME: f32 = 4.0;
/// How far into a window its edges can be grabbed to resize it.
const GRIP: f32 = 7.0;
const TILE: (f32, f32) = (96.0, 104.0);

/// What this computer is called on the desktop.
const COMPUTER: &str = if cfg!(target_os = "macos") { "This Mac" } else { "This Computer" };

#[derive(Clone)]
enum Icon {
    /// A glyph on a coloured circle: (icon, background, foreground).
    Glyph(&'static str, u32, u32),
    Image(PathBuf),
}

impl Icon {
    fn render(&self, size: f32) -> AnyElement {
        match self {
            Icon::Glyph(name, bg, fg) => ui::app_icon(name, size, *bg, *fg).into_any_element(),
            // The phone's own icons keep their shape (Android has already masked them).
            Icon::Image(path) => img(path.clone()).size(px(size)).flex_none().object_fit(gpui::ObjectFit::Contain).into_any_element(),
        }
    }
}

/// The desktop's own apps.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Phone,
    Files,
    Computer,
    Settings,
}

impl Place {
    const ALL: [Place; 4] = [Place::Phone, Place::Files, Place::Computer, Place::Settings];

    fn key(self) -> &'static str {
        match self {
            Place::Phone => "place:phone",
            Place::Files => "place:files",
            Place::Computer => "place:computer",
            Place::Settings => "place:settings",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Place::Phone => Icon::Glyph("phone", 0x284777, 0xd6e3ff),
            Place::Files => Icon::Glyph("folder", 0x5d4200, 0xffdea6),
            Place::Computer => Icon::Glyph("laptop", 0x1f4d4a, 0x9cf1e9),
            Place::Settings => Icon::Glyph("settings", 0x45464f, 0xe3e2e6),
        }
    }
}

enum Content {
    Video(Entity<VideoView>),
    Files(Entity<FilesView>),
    Settings(Entity<SettingsView>),
    Preview(Entity<PreviewView>),
}

struct Win {
    id: usize,
    /// Place key or "app:<package>": what the taskbar groups it under.
    key: String,
    title: SharedString,
    icon: Icon,
    content: Content,
    /// The app's package, for app windows.
    package: Option<String>,
    bounds: Bounds<Pixels>,
    minimized: bool,
    /// Where to go back to when un-maximizing.
    restore: Option<Bounds<Pixels>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Panel {
    Quick,
    Notifications,
}

/// A reply being typed to a notification.
struct Reply {
    key: String,
    action: u32,
    text: String,
}

enum Drag {
    Move { id: usize, start: Point<Pixels>, origin: Point<Pixels> },
    /// Resizing from the edges named (left, right, bottom).
    Resize { id: usize, start: Point<Pixels>, bounds: Bounds<Pixels>, left: bool, right: bool, bottom: bool },
}

/// A window that was open when the desktop was last used.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Open {
    /// Its key: a place's, or "app:<package>".
    key: String,
    minimized: bool,
    bounds: [f32; 4],
    /// Where it goes back to, if it's maximized or snapped.
    restore: Option<[f32; 4]>,
}

fn to_array(b: Bounds<Pixels>) -> [f32; 4] {
    [f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height)]
}

fn from_array([x, y, w, h]: [f32; 4]) -> Bounds<Pixels> {
    Bounds::new(Point::new(px(x), px(y)), size(px(w), px(h)))
}

/// What the desktop remembers between runs (in Tether's data folder).
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    pins: Vec<String>,
    wallpaper: usize,
    software_decoding: bool,
    /// Where each kind of window was last (x, y, width, height), by its key.
    windows: HashMap<String, [f32; 4]>,
    /// Reopen the last session's windows.
    reopen: bool,
    /// The windows open on each phone's desktop, back to front, by the phone's model.
    sessions: HashMap<String, Vec<Open>>,
}

impl Default for Saved {
    fn default() -> Self {
        Saved { pins: Vec::new(), wallpaper: 0, software_decoding: false, windows: HashMap::new(), reopen: true, sessions: HashMap::new() }
    }
}

pub struct Desktop {
    core: Arc<Core>,
    serial: String,
    device_name: String,
    /// What this phone's session is saved under: its model as adb has it, the same over USB and Wi-Fi.
    model: String,
    data_file: PathBuf,
    handle: Option<AnyWindowHandle>,
    phone: Entity<Phone>,
    apps: Vec<DeviceApp>,
    apps_loading: bool,
    saved: Saved,
    windows: Vec<Win>,
    /// The last session's windows are back (or there were none). Until then the session isn't saved
    /// over, so a phone that doesn't answer doesn't lose it.
    restored: bool,
    restoring: bool,
    next_id: usize,
    drag: Option<Drag>,
    launcher: bool,
    search: String,
    panel: Option<Panel>,
    reply: Option<Reply>,
    /// New notifications shown briefly above the taskbar.
    toasts: Vec<PhoneNotification>,
    /// Notifications seen so far (None until the first read, which isn't toasted).
    seen: Option<HashSet<String>>,
    /// A short message above the taskbar.
    notice: Option<SharedString>,
    selected_icon: Option<String>,
    /// Where a window being dragged would snap to (half the screen, or all of it).
    snap: Option<Bounds<Pixels>>,
    /// The window switcher (Alt-Tab): which entry is picked, most recent first.
    switcher: Option<usize>,
    focus: FocusHandle,
}

impl Desktop {
    pub fn new(core: Arc<Core>, serial: String, device_name: String, model: String, data_dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let data_file = data_dir.join("gpui-desktop.json");
        let saved: Saved = std::fs::read(&data_file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        video::SOFTWARE.store(saved.software_decoding, Ordering::Relaxed);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let phone = cx.new(|cx| Phone::new(core.clone(), serial.clone(), cx));
        cx.observe(&phone, |this, _, cx| this.phone_changed(cx)).detach();
        let mut desktop = Desktop {
            core,
            serial,
            device_name,
            model,
            data_file,
            handle: Some(window.window_handle()),
            phone,
            apps: Vec::new(),
            apps_loading: true,
            saved,
            windows: Vec::new(),
            restored: false,
            restoring: false,
            next_id: 1,
            drag: None,
            launcher: false,
            search: String::new(),
            panel: None,
            reply: None,
            toasts: Vec::new(),
            seen: None,
            notice: None,
            selected_icon: None,
            snap: None,
            switcher: None,
            focus,
        };
        desktop.load_apps(false, cx);
        desktop
    }

    /// The phone's state changed: toast new notifications (not on the first read, nor in Do Not
    /// Disturb, nor while their panel is open).
    fn phone_changed(&mut self, cx: &mut Context<Self>) {
        let phone = self.phone.read(cx);
        let keys: HashSet<String> = phone.notifications.iter().map(|n| n.key.clone()).collect();
        let quiet = phone.quick.as_ref().is_some_and(|q| q.do_not_disturb) || self.panel == Some(Panel::Notifications);
        if let Some(seen) = &self.seen {
            let new: Vec<PhoneNotification> = phone.notifications.iter().filter(|n| !seen.contains(&n.key)).cloned().collect();
            if !quiet {
                for n in new {
                    let key = n.key.clone();
                    self.toasts.retain(|t| t.key != key);
                    self.toasts.insert(0, n);
                    self.toasts.truncate(3);
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_secs(6)).await;
                        let _ = this.update(cx, |this, cx| {
                            this.toasts.retain(|t| t.key != key);
                            cx.notify();
                        });
                    })
                    .detach();
                }
            }
        }
        // Gone from the phone: gone from the toasts too.
        self.toasts.retain(|t| keys.contains(&t.key));
        self.seen = Some(keys);
        cx.notify();
    }

    fn show_notice(&mut self, text: &str, cx: &mut Context<Self>) {
        let text: SharedString = text.to_string().into();
        self.notice = Some(text.clone());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice.as_ref() == Some(&text) {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn load_apps(&mut self, fresh: bool, cx: &mut Context<Self>) {
        let (core, serial) = (self.core.clone(), self.serial.clone());
        self.apps_loading = true;
        cx.spawn(async move |this, cx| {
            let apps = cx.background_executor().spawn(async move { core.apps(serial, fresh) }).await;
            let restore = this.update(cx, |this, cx| {
                this.apps_loading = false;
                let loaded = apps.is_ok();
                if let Ok(mut apps) = apps {
                    apps.sort_by_key(|a| a.name.to_lowercase());
                    this.apps = apps;
                }
                cx.notify();
                loaded && !this.restored && !std::mem::replace(&mut this.restoring, true)
            });
            if matches!(restore, Ok(true)) {
                Self::restore_session(this, cx).await;
            }
        })
        .detach();
        cx.notify();
    }

    /// Reopens the last session's windows, one at a time: each phone window starts a server and an app
    /// on the phone.
    async fn restore_session(this: WeakEntity<Self>, cx: &mut gpui::AsyncApp) {
        let Ok((handle, session)) = this.update(cx, |this, _| {
            let session = if this.saved.reopen { this.saved.sessions.get(&this.model).cloned() } else { None };
            (this.handle, session.unwrap_or_default())
        }) else {
            return;
        };
        let Some(handle) = handle else { return };
        for open in session {
            let opened = handle.update(cx, |_, window, cx| this.update(cx, |this, cx| this.reopen(&open, window, cx)));
            let Ok(Ok(view)) = opened else { return };
            let Some(view) = view else { continue };
            for _ in 0..100 {
                if view.read_with(cx, |view, _| view.settled()) {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(150)).await;
            }
        }
        let _ = this.update(cx, |this, _| {
            this.restored = true;
            this.save_session();
        });
    }

    /// Opens one of the last session's windows where it was. Returns its video, if it shows the phone.
    fn reopen(&mut self, open: &Open, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<VideoView>> {
        // Already opened by hand, or uninstalled since.
        let package = open.key.strip_prefix("app:");
        let there = self.windows.iter().any(|w| w.key == open.key) && open.key != Place::Files.key() && open.key != Place::Computer.key();
        if there || package.is_some_and(|p| !self.apps.iter().any(|a| a.package == p)) {
            return None;
        }
        let last = self.next_id;
        // Opening a window closes these; they may be in use while the rest come back.
        let (launcher, panel) = (self.launcher, self.panel);
        self.open_key(&open.key, window, cx);
        (self.launcher, self.panel) = (launcher, panel);
        let area = Self::area(window).size;
        let win = self.windows.last_mut().filter(|w| w.id > last)?;
        let b = from_array(open.bounds);
        // Only if it still fits: the desktop may be smaller now.
        if b.origin.x + px(80.0) <= area.width && b.origin.y >= px(0.0) && b.origin.y + px(CAPTION) <= area.height && b.size.width <= area.width && b.size.height <= area.height {
            win.bounds = b;
            win.restore = open.restore.map(from_array);
        }
        win.minimized = open.minimized;
        cx.notify();
        match &win.content {
            Content::Video(view) => Some(view.clone()),
            _ => None,
        }
    }

    /// Notes which windows are open, for next time. Previews aren't kept: their files may be temporary.
    fn save_session(&mut self) {
        if !self.restored {
            return;
        }
        let session: Vec<Open> = self
            .windows
            .iter()
            .filter(|w| !matches!(w.content, Content::Preview(_)))
            .map(|w| Open { key: w.key.clone(), minimized: w.minimized, bounds: to_array(w.bounds), restore: w.restore.map(to_array) })
            .collect();
        if self.saved.sessions.get(&self.model) != Some(&session) {
            self.saved.sessions.insert(self.model.clone(), session);
            self.save();
        }
    }

    fn save(&self) {
        if let Ok(json) = serde_json::to_vec_pretty(&self.saved) {
            let _ = std::fs::write(&self.data_file, json);
        }
    }

    fn toggle_pin(&mut self, package: &str, cx: &mut Context<Self>) {
        if let Some(i) = self.saved.pins.iter().position(|p| p == package) {
            self.saved.pins.remove(i);
        } else {
            self.saved.pins.push(package.to_string());
        }
        self.save();
        cx.notify();
    }

    fn app_icon(&self, package: &str) -> (String, Icon) {
        match self.apps.iter().find(|a| a.package == package) {
            Some(app) => (app.name.clone(), app.icon_path.clone().map(|p| Icon::Image(p.into())).unwrap_or(Icon::Glyph("android", 0x2f4f1f, 0xbcf08a))),
            None => (package.to_string(), Icon::Glyph("android", 0x2f4f1f, 0xbcf08a)),
        }
    }

    fn place_name(&self, place: Place) -> String {
        match place {
            Place::Phone => self.device_name.clone(),
            Place::Files => "Files".into(),
            Place::Computer => COMPUTER.into(),
            Place::Settings => "Settings".into(),
        }
    }

    // --- windows ----------------------------------------------------------

    fn area(window: &Window) -> Bounds<Pixels> {
        let viewport = window.viewport_size();
        Bounds::new(Point::new(px(0.0), px(0.0)), size(viewport.width, viewport.height - px(TASKBAR)))
    }

    /// A new window's place: cascaded from the top left, kept on screen.
    /// A new window's place: where this kind of window was last, else cascaded from the top
    /// left; kept on screen.
    fn place(&self, key: &str, wanted: gpui::Size<Pixels>, window: &Window) -> Bounds<Pixels> {
        let area = Self::area(window);
        if let Some([x, y, w, h]) = self.saved.windows.get(key).copied() {
            let w = px(w).min(area.size.width).max(px(320.0));
            let h = px(h).min(area.size.height).max(px(240.0));
            let x = px(x).max(px(0.0)).min(area.size.width - px(80.0));
            let y = px(y).max(px(0.0)).min(area.size.height - px(CAPTION));
            if !self.windows.iter().any(|win| win.bounds.origin == Point::new(x, y)) {
                return Bounds::new(Point::new(x, y), size(w, h));
            }
        }
        let step = (self.windows.len() % 8) as f32 * 28.0;
        let w = wanted.width.min(area.size.width - px(40.0));
        let h = wanted.height.min(area.size.height - px(20.0));
        let x = (TILE.0 + 40.0 + step).min(f32::from(area.size.width - w).max(0.0));
        let y = (12.0 + step).min(f32::from(area.size.height - h).max(0.0));
        Bounds::new(Point::new(px(x), px(y)), size(w, h))
    }

    /// Remembers where a window is, for the next one of its kind.
    fn remember(&mut self, id: usize) {
        if let Some(win) = self.windows.iter().find(|w| w.id == id && w.restore.is_none()) {
            self.saved.windows.insert(win.key.clone(), to_array(win.bounds));
            self.save();
        }
    }

    fn add(&mut self, win: Win, window: &mut Window, cx: &mut Context<Self>) {
        let id = win.id;
        self.windows.push(win);
        self.focus_window(id, window, cx);
    }

    fn new_id(&mut self) -> usize {
        self.next_id += 1;
        self.next_id
    }

    fn focus_window(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.windows.iter().position(|w| w.id == id) else { return };
        let mut win = self.windows.remove(index);
        win.minimized = false;
        let handle = match &win.content {
            Content::Video(view) => view.read(cx).focus_handle().clone(),
            Content::Files(view) => view.read(cx).focus_handle().clone(),
            Content::Preview(view) => view.read(cx).focus_handle().clone(),
            Content::Settings(_) => self.focus.clone(),
        };
        window.focus(&handle, cx);
        self.windows.push(win);
        self.launcher = false;
        self.panel = None;
        self.save_session();
        cx.notify();
    }

    fn focused(&self) -> Option<usize> {
        self.windows.iter().rev().find(|w| !w.minimized).map(|w| w.id)
    }

    fn minimize(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some(win) = self.windows.iter_mut().find(|w| w.id == id) {
            win.minimized = true;
        }
        self.save_session();
        cx.notify();
    }

    fn close(&mut self, id: usize, cx: &mut Context<Self>) {
        self.remember(id);
        // Dropping the window's view stops its client (and the app's display).
        self.windows.retain(|w| w.id != id);
        self.save_session();
        cx.notify();
    }

    fn toggle_maximize(&mut self, id: usize, window: &Window, cx: &mut Context<Self>) {
        let area = Self::area(window);
        let ratio = self.ratio(id, cx);
        if let Some(win) = self.windows.iter_mut().find(|w| w.id == id) {
            match win.restore.take() {
                Some(bounds) => win.bounds = bounds,
                None => {
                    win.restore = Some(win.bounds);
                    win.bounds = match ratio {
                        // The phone's screen: as tall as fits, centred.
                        Some(r) => {
                            let fitted = Self::fit(area, r, true);
                            Bounds::new(Point::new(area.origin.x + (area.size.width - fitted.size.width) / 2.0, area.origin.y), fitted.size)
                        }
                        None => area,
                    };
                }
            }
        }
        self.save_session();
        cx.notify();
    }

    /// The width-to-height ratio a window keeps: the phone's screen window keeps the phone's.
    fn ratio(&self, id: usize, cx: &gpui::App) -> Option<f32> {
        let win = self.windows.iter().find(|w| w.id == id && w.package.is_none())?;
        let Content::Video(view) = &win.content else { return None };
        let (w, h) = view.read(cx).video_size()?;
        Some(w as f32 / h as f32)
    }

    /// `bounds` reshaped so its content has ratio `r`: its height follows its width, or (with
    /// `by_height`) the other way round. The origin stays.
    fn fit(bounds: Bounds<Pixels>, r: f32, by_height: bool) -> Bounds<Pixels> {
        let chrome = (2.0 * FRAME, CAPTION + FRAME);
        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let (w, h) = if by_height { ((h - chrome.1).max(80.0) * r + chrome.0, h) } else { (w, (w - chrome.0).max(80.0) / r + chrome.1) };
        Bounds::new(bounds.origin, size(px(w), px(h)))
    }

    /// Keeps the phone's screen window at the phone's ratio as frames come (and when it turns).
    fn watch_ratio(&mut self, view: &Entity<VideoView>, cx: &mut Context<Self>) {
        cx.observe(view, |this, view, cx| {
            if this.drag.is_some() {
                return;
            }
            let Some(id) = this.windows.iter().find(|w| matches!(&w.content, Content::Video(v) if *v == view)).map(|w| w.id) else { return };
            let Some(r) = this.ratio(id, cx) else { return };
            let Some(win) = this.windows.iter_mut().find(|w| w.id == id) else { return };
            let content = (f32::from(win.bounds.size.width) - 2.0 * FRAME, f32::from(win.bounds.size.height) - CAPTION - FRAME);
            if content.1 > 0.0 && ((content.0 / content.1) / r - 1.0).abs() > 0.02 {
                win.bounds = Self::fit(win.bounds, r, true);
                cx.notify();
            }
        })
        .detach();
    }

    fn open_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(package) = key.strip_prefix("app:") {
            return self.open_app(package, window, cx);
        }
        if let Some(place) = Place::ALL.into_iter().find(|p| p.key() == key) {
            self.open_place(place, window, cx);
        }
    }

    fn open_place(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.windows.iter().find(|w| w.key == place.key()).map(|w| w.id) {
            if place != Place::Files && place != Place::Computer {
                return self.focus_window(id, window, cx);
            }
        }
        let (core, serial) = (self.core.clone(), self.serial.clone());
        let (content, wanted) = match place {
            Place::Phone => {
                let view = cx.new(|cx| VideoView::new(core, serial, None, (0, 0), window, cx));
                self.watch_ratio(&view, cx);
                (Content::Video(view), size(px(400.0), px(860.0)))
            }
            Place::Files | Place::Computer => {
                let side = if place == Place::Files { Side::Phone } else { Side::Computer };
                let view = cx.new(|cx| FilesView::new(core, serial, side, cx));
                cx.subscribe_in(&view, window, |this, _, event: &PreviewFile, window, cx| this.open_preview(event.file.clone(), event.siblings.clone(), window, cx)).detach();
                (Content::Files(view), size(px(900.0), px(580.0)))
            }
            Place::Settings => {
                let (wallpaper, reopen, phone) = (self.saved.wallpaper, self.saved.reopen, self.phone.clone());
                let view = cx.new(|cx| SettingsView::new(phone, Section::Network, wallpaper, Some(reopen), cx));
                cx.subscribe(&view, |this, _, event: &SettingsEvent, cx| {
                    match event {
                        SettingsEvent::Wallpaper(i) => this.saved.wallpaper = *i,
                        SettingsEvent::Reopen(on) => this.saved.reopen = *on,
                        SettingsEvent::Decoding => this.saved.software_decoding = video::SOFTWARE.load(Ordering::Relaxed),
                    }
                    this.save();
                    cx.notify();
                })
                .detach();
                (Content::Settings(view), size(px(900.0), px(720.0)))
            }
        };
        let id = self.new_id();
        let bounds = self.place(place.key(), wanted, window);
        let win = Win { id, key: place.key().into(), title: self.place_name(place).into(), icon: place.icon(), content, package: None, bounds, minimized: false, restore: None };
        self.add(win, window, cx);
    }

    /// Shows a file in Preview, in its one window (opened if need be).
    fn open_preview(&mut self, file: PathBuf, siblings: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|cx| PreviewView::new(file, siblings, cx));
        let title: SharedString = view.read(cx).name().into();
        cx.observe(&view, |this, view, cx| {
            let name: SharedString = view.read(cx).name().into();
            if let Some(win) = this.windows.iter_mut().find(|w| matches!(&w.content, Content::Preview(v) if *v == view)) {
                win.title = name;
            }
        })
        .detach();
        if let Some(win) = self.windows.iter_mut().find(|w| w.key == "place:preview") {
            win.content = Content::Preview(view);
            win.title = title;
            let id = win.id;
            return self.focus_window(id, window, cx);
        }
        let id = self.new_id();
        let bounds = self.place("place:preview", size(px(960.0), px(680.0)), window);
        let win = Win { id, key: "place:preview".into(), title, icon: Icon::Glyph("image", 0x4a2f5e, 0xf0d7ff), content: Content::Preview(view), package: None, bounds, minimized: false, restore: None };
        self.add(win, window, cx);
    }

    fn open_settings(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        self.open_place(Place::Settings, window, cx);
        if let Some(Content::Settings(view)) = self.windows.iter().find(|w| w.key == Place::Settings.key()).map(|w| &w.content) {
            view.update(cx, |view, cx| view.show(section, cx));
        }
    }

    /// The display size, in pixels, for a phone app shown in a window of `inner` size.
    fn display_for(inner: gpui::Size<Pixels>, scale: f32) -> (u32, u32) {
        (((f32::from(inner.width) - 2.0 * FRAME) * scale) as u32 & !1, ((f32::from(inner.height) - CAPTION - FRAME) * scale) as u32 & !1)
    }

    /// Opens an app in a window of its own (on a new virtual display sized to the window).
    fn open_app(&mut self, package: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.windows.iter().find(|w| w.package.as_deref() == Some(package)).map(|w| w.id) {
            return self.focus_window(id, window, cx);
        }
        let (name, icon) = self.app_icon(package);
        let bounds = self.place(&format!("app:{package}"), size(px(1000.0), px(680.0)), window);
        let display = Self::display_for(bounds.size, window.scale_factor());
        let (core, serial, app) = (self.core.clone(), self.serial.clone(), package.to_string());
        let view = cx.new(|cx| VideoView::new(core, serial, Some(app), display, window, cx));
        let id = self.new_id();
        let win = Win { id, key: format!("app:{package}"), title: name.into(), icon, content: Content::Video(view), package: Some(package.to_string()), bounds, minimized: false, restore: None };
        self.add(win, window, cx);
    }

    /// Moves a phone window out of the desktop into a window of its own on the computer. The same
    /// stream moves with it, so the app carries on where it was; an app's display follows the new
    /// window's size.
    fn detach(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.windows.iter().position(|w| w.id == id) else { return };
        let Content::Video(video) = &self.windows[index].content else { return };
        let video = video.clone();
        self.remember(id);
        let win = self.windows.remove(index);
        self.save_session();
        cx.notify();
        let (title, icon, key, package, inner) = (win.title.clone(), win.icon.clone(), win.key.clone(), win.package.clone(), win.bounds.size);
        let origin = window.bounds().origin + win.bounds.origin;
        let (desktop, desktop_window) = (cx.entity().downgrade(), self.handle);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(origin, inner))),
            titlebar: Some(TitlebarOptions { title: Some(title.clone()), ..Default::default() }),
            window_min_size: Some(size(px(240.0), px(240.0))),
            ..Default::default()
        };
        let opening = cx.open_window(options, move |window, cx| {
            let handle = video.read(cx).focus_handle().clone();
            window.focus(&handle, cx);
            cx.new(|_| Detached { video, title, icon, key, package, desktop, desktop_window })
        });
        cx.spawn(async move |_, _| {
            if let Err(e) = opening.await {
                eprintln!("Couldn't pop the window out: {e:#}");
            }
        })
        .detach();
    }

    /// Takes a popped-out window back onto the desktop, stream and all.
    #[allow(clippy::too_many_arguments)]
    fn attach(&mut self, video: Entity<VideoView>, title: SharedString, icon: Icon, key: String, package: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if package.is_none() {
            self.watch_ratio(&video, cx);
        }
        let id = self.new_id();
        let bounds = self.place(&key, size(px(1000.0), px(680.0)), window);
        let win = Win { id, key, title, icon, content: Content::Video(video), package, bounds, minimized: false, restore: None };
        self.add(win, window, cx);
    }

    /// The video view of the app window showing `package`, if there is one.
    fn app_view(&self, package: &str) -> Option<Entity<VideoView>> {
        self.windows.iter().find(|w| w.package.as_deref() == Some(package)).and_then(|w| match &w.content {
            Content::Video(view) => Some(view.clone()),
            _ => None,
        })
    }

    /// Opens a notification in its app's window. With Tether Buddy it runs the notification's
    /// own action there (opening that chat, say); without, it opens the app.
    fn open_notification(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        self.panel = None;
        self.toasts.retain(|t| t.key != key);
        let phone = self.phone.read(cx);
        let Some(n) = phone.notifications.iter().find(|n| n.key == key).cloned() else { return };
        let buddy = phone.buddy_ready();
        let launchable = self.apps.iter().any(|a| a.package == n.package);
        if launchable {
            self.open_app(&n.package, window, cx);
            let Some(view) = self.app_view(&n.package).filter(|_| buddy) else { return };
            let (core, serial) = (self.core.clone(), self.serial.clone());
            let phone = self.phone.clone();
            cx.spawn(async move |this, cx| {
                // The window's display exists once its client has started.
                for _ in 0..50 {
                    if let Some(display) = view.read_with(cx, |view, _| view.display_id()) {
                        let (core, serial, key) = (core.clone(), serial.clone(), key.clone());
                        let opened = cx.background_executor().spawn(async move { core.open_notification_on(serial, key, display) }).await;
                        if !matches!(opened, Ok(true)) {
                            let _ = this.update(cx, |this, cx| this.show_notice("Tether Buddy couldn't open that notification, so the app opened instead", cx));
                        }
                        phone.update(cx, |phone, cx| phone.refresh_soon(cx));
                        return;
                    }
                    cx.background_executor().timer(Duration::from_millis(200)).await;
                }
            })
            .detach();
        } else if buddy {
            // Not an app with a window (Android System, say): it opens on the phone's own screen.
            let (core, serial) = (self.core.clone(), self.serial.clone());
            cx.background_executor().spawn(async move { core.open_notification(serial, key) }).detach();
            self.open_place(Place::Phone, window, cx);
        } else {
            self.show_notice("Turn on Tether Buddy in the notifications panel to open notifications like this one", cx);
        }
    }

    fn start_reply(&mut self, key: String, action: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.reply = Some(Reply { key, action, text: String::new() });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn send_reply(&mut self, cx: &mut Context<Self>) {
        let Some(reply) = self.reply.take() else { return };
        if reply.text.trim().is_empty() {
            self.reply = Some(reply);
            return;
        }
        self.phone.update(cx, |phone, cx| phone.action(reply.key, reply.action, Some(reply.text), cx));
        self.show_notice("Reply sent", cx);
    }

    fn toggle_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        self.panel = if self.panel == Some(panel) { None } else { Some(panel) };
        self.launcher = false;
        self.reply = None;
        if self.panel == Some(Panel::Quick) {
            self.phone.update(cx, |phone, cx| phone.refresh_quick(cx));
        }
        if self.panel == Some(Panel::Notifications) {
            self.toasts.clear();
        }
        cx.notify();
    }

    // --- input ------------------------------------------------------------

    fn mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            return;
        }
        let area = Self::area(window);
        match *drag {
            Drag::Move { id, start, origin } => {
                if let Some(win) = self.windows.iter_mut().find(|w| w.id == id) {
                    let mut new = origin + (event.position - start);
                    // Keep the caption reachable.
                    new.y = new.y.max(area.origin.y).min(area.origin.y + area.size.height - px(CAPTION));
                    new.x = new.x.max(px(80.0) - win.bounds.size.width).min(area.size.width - px(80.0));
                    win.bounds.origin = new;
                    win.restore = None;
                }
                // At an edge: snap to that half, or to the whole screen at the top.
                let (x, y, half) = (event.position.x, event.position.y, area.size.width / 2.0);
                self.snap = if x <= px(6.0) {
                    Some(Bounds::new(area.origin, size(half, area.size.height)))
                } else if x >= area.size.width - px(6.0) {
                    Some(Bounds::new(Point::new(half, area.origin.y), size(half, area.size.height)))
                } else if y <= px(6.0) {
                    Some(area)
                } else {
                    None
                };
            }
            Drag::Resize { id, start, bounds, left, right, bottom } => {
                let ratio = self.ratio(id, cx);
                if let Some(win) = self.windows.iter_mut().find(|w| w.id == id) {
                    let delta = event.position - start;
                    let (min_w, min_h) = (px(320.0), px(240.0));
                    let mut new = bounds;
                    if right {
                        new.size.width = (bounds.size.width + delta.x).max(min_w);
                    }
                    if left {
                        new.size.width = (bounds.size.width - delta.x).max(min_w);
                        new.origin.x = bounds.origin.x + bounds.size.width - new.size.width;
                    }
                    if bottom {
                        new.size.height = (bounds.size.height + delta.y).max(min_h).min(area.size.height - bounds.origin.y);
                    }
                    if let Some(r) = ratio {
                        // Both sides move together: by the width when a side moves, else the height.
                        let right_edge = new.origin.x + new.size.width;
                        new = Self::fit(new, r, !(left || right));
                        if left {
                            new.origin.x = right_edge - new.size.width;
                        }
                    }
                    win.bounds = new;
                    win.restore = None;
                }
            }
        }
        cx.notify();
    }

    /// APKs dropped on the desktop (not on a window) are installed on the phone.
    fn drop_files(&mut self, paths: &gpui::ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let pointer = window.mouse_position();
        if self.windows.iter().any(|w| !w.minimized && w.bounds.contains(&pointer)) || pointer.y > Self::area(window).size.height {
            return;
        }
        let apks: Vec<PathBuf> = paths.paths().iter().filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("apk"))).cloned().collect();
        if apks.is_empty() {
            return self.show_notice("Drop APK files here to install them on the phone (other files go in a Files window)", cx);
        }
        for apk in apks {
            let name = apk.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            self.show_notice(&format!("Installing {name}… the phone may ask to confirm"), cx);
            let (core, serial) = (self.core.clone(), self.serial.clone());
            cx.spawn(async move |this, cx| {
                let result = cx.background_executor().spawn(async move { core.install_apk(serial, apk.to_string_lossy().into_owned()) }).await;
                let _ = this.update(cx, |this, cx| match result {
                    Ok(()) => {
                        this.show_notice(&format!("Installed {name}"), cx);
                        this.load_apps(true, cx);
                    }
                    Err(e) => this.show_notice(&format!("Couldn't install {name}: {e}"), cx),
                });
            })
            .detach();
        }
    }

    /// A drag ended: snap if it ended at an edge, and remember where the window is.
    fn end_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        let (id, origin) = match drag {
            Drag::Move { id, origin, .. } => (id, Some(origin)),
            Drag::Resize { id, .. } => (id, None),
        };
        let ratio = self.ratio(id, cx);
        if let (Some(snap), Some(origin)) = (self.snap.take(), origin) {
            if let Some(win) = self.windows.iter_mut().find(|w| w.id == id) {
                win.restore = Some(Bounds::new(origin, win.bounds.size));
                win.bounds = snap;
                if let Some(r) = ratio {
                    win.bounds = Self::fit(snap, r, true);
                }
            }
        } else {
            self.remember(id);
        }
        self.save_session();
        self.snap = None;
        cx.notify();
    }

    /// Alt-Tab: the next (or, with Shift, previous) window, most recent first.
    fn switch(&mut self, back: bool, cx: &mut Context<Self>) {
        let count = self.windows.len();
        if count == 0 {
            return;
        }
        let next = match self.switcher {
            None => usize::from(count > 1),
            Some(i) if back => (i + count - 1) % count,
            Some(i) => (i + 1) % count,
        };
        self.switcher = Some(next);
        cx.notify();
    }

    fn switcher_panel(&self, picked: usize) -> impl IntoElement {
        let mut row = div().flex().gap_2();
        for (i, win) in self.windows.iter().rev().enumerate() {
            row = row.child(
                div()
                    .w(px(120.0))
                    .p_3()
                    .rounded_2xl()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .when(i == picked, |d| d.bg(rgba(0xa8c7fa33)).border_1().border_color(rgb(ui::ACCENT)))
                    .child(win.icon.render(48.0))
                    .child(div().max_w(px(108.0)).text_xs().text_center().truncate().child(win.title.clone())),
            );
        }
        div().absolute().top_0().left_0().size_full().flex().items_center().justify_center().child(div().p_3().rounded_3xl().bg(ui::glass()).shadow_2xl().text_color(rgb(ui::TEXT)).child(row))
    }

    /// Follows a window drag anywhere in the app window: windows block the mouse from what's
    /// behind them, so the desktop's own listeners wouldn't see moves over them.
    fn drag_listener(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let moving = this.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = moving.update(cx, |this, cx| this.mouse_move(event, window, cx));
                    }
                });
                let releasing = this.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = releasing.update(cx, |this, cx| this.end_drag(cx));
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.platform {
            if keystroke.key == "v" {
                if let (Some(reply), Some(text)) = (&mut self.reply, cx.read_from_clipboard().and_then(|c| c.text())) {
                    reply.text.push_str(&text);
                    cx.notify();
                }
                return;
            }
            match keystroke.key.as_str() {
                "w" => {
                    if let Some(id) = self.focused() {
                        self.close(id, cx);
                    }
                }
                "m" => {
                    if let Some(id) = self.focused() {
                        self.minimize(id, cx);
                    }
                }
                "e" if keystroke.modifiers.shift => self.open_place(Place::Computer, window, cx),
                "e" => self.open_place(Place::Files, window, cx),
                "k" => self.toggle_launcher(window, cx),
                "," => self.open_place(Place::Settings, window, cx),
                _ => {}
            }
            return;
        }
        if let Some(reply) = &mut self.reply {
            match keystroke.key.as_str() {
                "escape" => self.reply = None,
                "enter" => self.send_reply(cx),
                "backspace" => {
                    reply.text.pop();
                }
                _ => {
                    if let Some(text) = &keystroke.key_char {
                        if !keystroke.modifiers.control {
                            reply.text.push_str(text);
                        }
                    }
                }
            }
            cx.notify();
            return;
        }
        if !self.launcher {
            if keystroke.key == "escape" && self.panel.is_some() {
                self.panel = None;
                cx.notify();
            }
            return;
        }
        match keystroke.key.as_str() {
            "escape" => self.launcher = false,
            "backspace" => {
                self.search.pop();
            }
            "enter" => {
                if let Some(package) = self.matching_apps().first().map(|a| a.package.clone()) {
                    self.launcher = false;
                    self.open_app(&package, window, cx);
                }
            }
            _ => {
                if let Some(text) = &keystroke.key_char {
                    if !keystroke.modifiers.control {
                        self.search.push_str(text);
                    }
                }
            }
        }
        cx.notify();
    }

    fn toggle_launcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.launcher = !self.launcher;
        self.panel = None;
        self.search.clear();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn matching_apps(&self) -> Vec<&DeviceApp> {
        let search = self.search.to_lowercase();
        self.apps.iter().filter(|a| search.is_empty() || a.name.to_lowercase().contains(&search) || a.package.contains(&search)).collect()
    }

    // --- drawing ----------------------------------------------------------

    fn desktop_icons(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut items: Vec<(String, SharedString, Icon)> = Place::ALL.into_iter().map(|p| (p.key().to_string(), self.place_name(p).into(), p.icon())).collect();
        items.insert(3, ("launcher".into(), "All apps".into(), Icon::Glyph("apps", 0x3e4759, 0xdae2f9)));
        for package in &self.saved.pins {
            let (name, icon) = self.app_icon(package);
            items.push((format!("app:{package}"), name.into(), icon));
        }
        let per_column = ((f32::from(Self::area(window).size.height) - 16.0) / TILE.1).floor().max(1.0) as usize;
        let mut layer = div().absolute().top_0().left_0().size_full();
        for (i, (key, label, icon)) in items.into_iter().enumerate() {
            let (column, row) = (i / per_column, i % per_column);
            let selected = self.selected_icon.as_deref() == Some(key.as_str());
            let open_key = key.clone();
            layer = layer.child(
                div()
                    .id(SharedString::from(key.clone()))
                    .absolute()
                    .left(px(10.0 + column as f32 * TILE.0))
                    .top(px(10.0 + row as f32 * TILE.1))
                    .w(px(TILE.0 - 8.0))
                    .h(px(TILE.1 - 6.0))
                    .rounded_2xl()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_1p5()
                    .cursor_pointer()
                    .when(selected, |d| d.bg(rgba(0xa8c7fa40)))
                    .when(!selected, |d| d.hover(|s| s.bg(rgba(0xffffff1a))))
                    .child(icon.render(52.0))
                    .child(div().max_w(px(TILE.0 - 12.0)).text_xs().text_center().line_clamp(2).text_color(rgb(0xffffff)).child(label))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        if event.click_count() >= 2 {
                            this.selected_icon = None;
                            if open_key == "launcher" {
                                this.toggle_launcher(window, cx);
                            } else {
                                this.open_key(&open_key, window, cx);
                            }
                        } else {
                            this.selected_icon = Some(open_key.clone());
                            cx.notify();
                        }
                    }))
                    .when(key.starts_with("app:"), |d| {
                        let package = key.trim_start_matches("app:").to_string();
                        d.on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| this.toggle_pin(&package, cx)))
                            .tooltip(|_, cx| cx.new(|_| Tooltip("Double-click to open · right-click to remove".into())).into())
                    }),
            );
        }
        layer
    }

    pub fn caption_button(id: SharedString, glyph: &'static str) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .size(px(30.0))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(rgba(0xffffff1f)))
            .active(|s| s.bg(rgba(0xffffff33)))
            .child(icon(glyph, 18.0, ui::TEXT))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }

    fn window_frame(&self, win: &Win, focused: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let id = win.id;
        let b = win.bounds;
        let (content, status, video): (AnyElement, String, Option<Entity<VideoView>>) = match &win.content {
            Content::Video(view) => {
                let v = view.read(cx);
                let status = if v.fps > 0.0 { format!("{:.0} fps", v.fps) } else { v.status.to_string() };
                (view.clone().into_any_element(), status, Some(view.clone()))
            }
            Content::Files(view) => (view.clone().into_any_element(), view.read(cx).path().to_string(), None),
            Content::Settings(view) => (view.clone().into_any_element(), String::new(), None),
            Content::Preview(view) => (view.clone().into_any_element(), String::new(), None),
        };
        let nav = |name: &'static str, glyph: &'static str, key: NavKey| {
            let video = video.clone();
            Self::caption_button(SharedString::from(format!("{name}-{id}")), glyph).on_click(move |_, _, cx| {
                if let Some(video) = &video {
                    video.read(cx).press(key);
                }
            })
        };
        let caption = div()
            .id(("caption", id))
            .h(px(CAPTION))
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .pl_3()
            .pr_1()
            .child(win.icon.render(22.0))
            .child(div().ml_1().text_sm().font_weight(gpui::FontWeight::MEDIUM).truncate().child(win.title.clone()))
            .child(div().ml_2().flex_1().min_w_0().truncate().text_xs().text_color(rgb(ui::DIM)).child(status))
            .when(video.is_some(), |d| {
                d.child(nav("back", "nav_back", NavKey::Back))
                    .child(nav("home", "nav_home", NavKey::Home))
                    .child(nav("recents", "nav_recents", NavKey::Recents))
                    .child(div().w(px(1.0)).h(px(18.0)).mx_1().bg(rgb(ui::BORDER)))
                    .child(
                        Self::caption_button(SharedString::from(format!("detach-{id}")), "open")
                            .tooltip(|_, cx| cx.new(|_| Tooltip("Pop out into its own window".into())).into())
                            .on_click(cx.listener(move |this, _, window, cx| this.detach(id, window, cx))),
                    )
            })
            .child(Self::caption_button(SharedString::from(format!("min-{id}")), "minimize").on_click(cx.listener(move |this, _, _, cx| this.minimize(id, cx))))
            .child(
                Self::caption_button(SharedString::from(format!("max-{id}")), if win.restore.is_some() { "restore" } else { "maximize" })
                    .on_click(cx.listener(move |this, _, window, cx| this.toggle_maximize(id, window, cx))),
            )
            .child(
                Self::caption_button(SharedString::from(format!("close-{id}")), "close")
                    .hover(|s| s.bg(rgb(0x8c1d18)))
                    .on_click(cx.listener(move |this, _, _, cx| this.close(id, cx))),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if event.click_count >= 2 {
                        this.toggle_maximize(id, window, cx);
                        return;
                    }
                    if let Some(win) = this.windows.iter().find(|w| w.id == id) {
                        this.drag = Some(Drag::Move { id, start: event.position, origin: win.bounds.origin });
                    }
                    this.focus_window(id, window, cx);
                }),
            );
        // Grips on the left, right and bottom edges and both bottom corners.
        let grip = |name: &'static str, left: bool, right: bool, bottom: bool, cursor: gpui::CursorStyle| {
            let mut handle = div().id(SharedString::from(format!("{name}-{id}"))).absolute().cursor(cursor).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if let Some(win) = this.windows.iter().find(|w| w.id == id) {
                        this.drag = Some(Drag::Resize { id, start: event.position, bounds: win.bounds, left, right, bottom });
                    }
                    if this.focused() != Some(id) {
                        this.focus_window(id, window, cx);
                    }
                }),
            );
            let corner = px(GRIP * 2.4);
            handle = match (left, right, bottom) {
                (true, false, false) => handle.left_0().top(px(CAPTION)).bottom(corner).w(px(GRIP)),
                (false, true, false) => handle.right_0().top(px(CAPTION)).bottom(corner).w(px(GRIP)),
                (false, false, true) => handle.bottom_0().left(corner).right(corner).h(px(GRIP)),
                (true, false, true) => handle.left_0().bottom_0().size(corner),
                _ => handle.right_0().bottom_0().size(corner),
            };
            handle
        };
        let grips = [
            grip("grip-l", true, false, false, gpui::CursorStyle::ResizeLeftRight),
            grip("grip-r", false, true, false, gpui::CursorStyle::ResizeLeftRight),
            grip("grip-b", false, false, true, gpui::CursorStyle::ResizeUpDown),
            grip("grip-bl", true, false, true, gpui::CursorStyle::ResizeUpRightDownLeft),
            grip("grip-br", false, true, true, gpui::CursorStyle::ResizeUpLeftDownRight),
        ];
        div()
            .id(("window", id))
            .absolute()
            .left(b.origin.x)
            .top(b.origin.y)
            .w(b.size.width)
            .h(b.size.height)
            .rounded_xl()
            .overflow_hidden()
            .when(focused, |d| d.border_1().border_color(rgb(0x4a4b53)))
            .shadow_2xl()
            // The caption's colour, round the content too: one frame.
            .bg(rgb(if focused { ui::TITLE } else { 0x1f2024 }))
            .text_color(rgb(ui::TEXT))
            .flex()
            .flex_col()
            // Windows hide what's behind them from the mouse (other windows, desktop icons).
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    if this.focused() != Some(id) {
                        this.focus_window(id, window, cx);
                    }
                }),
            )
            .child(caption)
            .child(div().flex_1().min_h_0().mx(px(FRAME)).mb(px(FRAME)).rounded_md().overflow_hidden().bg(rgb(ui::WINDOW)).child(content))
            .children(grips)
            // Opening (or coming back from the taskbar): rises a little and fades in.
            .with_animation(("window-in", id), slide(), move |d, t| d.top(b.origin.y + px((1.0 - t) * 14.0)).opacity(t))
    }

    fn launcher_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let apps = self.matching_apps();
        let mut grid = div().id("launcher-grid").flex_1().min_h_0().overflow_y_scroll().px_4().flex().flex_wrap().content_start();
        for (i, app) in apps.iter().enumerate() {
            let package = app.package.clone();
            let pin_package = app.package.clone();
            let pinned = self.saved.pins.contains(&app.package);
            let glyph = app.icon_path.clone().map(|p| Icon::Image(p.into())).unwrap_or(Icon::Glyph("android", 0x2f4f1f, 0xbcf08a));
            grid = grid.child(
                div()
                    .id(("app", i))
                    .group("tile")
                    .relative()
                    .w(px(112.0))
                    .h(px(108.0))
                    .rounded_2xl()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(0xffffff12)))
                    .child(glyph.render(54.0))
                    .child(div().max_w(px(100.0)).text_xs().text_center().truncate().child(app.name.clone()))
                    .child(
                        div()
                            .id(("pin", i))
                            .absolute()
                            .top_1()
                            .right_1()
                            .size(px(26.0))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(rgb(if pinned { ui::ACCENT } else { 0x3e4759 }))
                            .invisible()
                            .group_hover("tile", |s| s.visible())
                            .when(pinned, |d| d.visible())
                            .child(icon(if pinned { "pin" } else { "plus" }, 14.0, if pinned { ui::ON_ACCENT } else { 0xdae2f9 }))
                            .tooltip(move |_, cx| cx.new(|_| Tooltip(if pinned { "Remove from the desktop and taskbar" } else { "Add to the desktop and taskbar" }.into())).into())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_pin(&pin_package, cx);
                            })),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.launcher = false;
                        this.open_app(&package, window, cx);
                    })),
            );
        }
        if apps.is_empty() {
            let message = if self.apps_loading { "Loading apps… (the first time takes a while)" } else { "No apps match" };
            grid = grid.child(div().w_full().p_6().text_sm().text_center().text_color(rgb(ui::DIM)).child(message));
        }
        let search = if self.search.is_empty() { div().text_color(rgb(ui::DIM)).child("Search apps") } else { div().child(format!("{}▏", self.search)) };
        div()
            .id("launcher-scrim")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.launcher = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("launcher")
                    .absolute()
                    .left(px(8.0))
                    .bottom(px(TASKBAR + 8.0))
                    .w(px(720.0))
                    .h(px(600.0))
                    .rounded_3xl()
                    .border_1()
                    .border_color(rgba(0xffffff14))
                    .bg(ui::glass())
                    .shadow_2xl()
                    .text_color(rgb(ui::TEXT))
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .m_4()
                            .px_5()
                            .h(px(48.0))
                            .rounded_full()
                            .bg(rgb(0x2a2b30))
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(icon("search", 20.0, ui::DIM))
                            .child(div().flex_1().child(search))
                            .child(div().text_xs().text_color(rgb(ui::DIM)).child(format!("{} apps", apps.len()))),
                    )
                    .child(grid)
                    .child(
                        div()
                            .px_5()
                            .py_3()
                            .flex()
                            .items_center()
                            .gap_3()
                            .text_xs()
                            .text_color(rgb(ui::DIM))
                            .child(div().flex_1().child("Type to search · Enter opens the first match · + adds to the taskbar"))
                            .child(button("reload-apps", "Reload").child(icon("refresh", 14.0, 0xdae2f9)).on_click(cx.listener(|this, _, _, cx| this.load_apps(true, cx)))),
                    ),
            )
    }

    /// The icon for what's playing: its album art, else its app's icon.
    fn media_art(&self, size: f32, cx: &Context<Self>) -> AnyElement {
        let phone = self.phone.read(cx);
        let Some(playing) = &phone.playing else { return ui::app_icon("music", size, ui::TONAL, 0xdae2f9).into_any_element() };
        if let Some(art) = &playing.art_path {
            return img(PathBuf::from(art)).size(px(size)).flex_none().rounded_lg().into_any_element();
        }
        match self.apps.iter().find(|a| a.package == playing.package).and_then(|a| a.icon_path.clone()) {
            Some(path) => img(PathBuf::from(path)).size(px(size)).flex_none().object_fit(gpui::ObjectFit::Contain).into_any_element(),
            None => ui::app_icon("music", size, ui::TONAL, 0xdae2f9).into_any_element(),
        }
    }

    fn media_button(id: &'static str, glyph: &'static str, size: f32, filled: bool) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .size(px(size))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(filled, |d| d.bg(rgb(ui::ACCENT)).hover(|s| s.opacity(0.9)))
            .when(!filled, |d| d.hover(|s| s.bg(rgba(0xffffff1f))))
            .child(icon(glyph, size * 0.5, if filled { ui::ON_ACCENT } else { ui::TEXT }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }

    fn taskbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focused();
        // Pinned first (the desktop's own apps, then the user's), then whatever else is running.
        let mut keys: Vec<String> = Place::ALL.iter().map(|p| p.key().to_string()).collect();
        keys.extend(self.saved.pins.iter().map(|p| format!("app:{p}")));
        for win in &self.windows {
            if !keys.contains(&win.key) {
                keys.push(win.key.clone());
            }
        }
        let mut items = div().flex().items_center().gap_0p5();
        for (i, key) in keys.iter().enumerate() {
            let (name, glyph) = match (Place::ALL.iter().find(|p| p.key() == key), key.strip_prefix("app:")) {
                (Some(place), _) => (self.place_name(*place), place.icon()),
                (None, Some(package)) => self.app_icon(package),
                // The desktop's other windows (Preview): their own title and icon.
                (None, None) => match self.windows.iter().find(|w| &w.key == key) {
                    Some(win) => (win.title.to_string(), win.icon.clone()),
                    None => continue,
                },
            };
            let running: Vec<usize> = self.windows.iter().filter(|w| &w.key == key).map(|w| w.id).collect();
            let active = running.iter().any(|id| Some(*id) == focused);
            let key = key.clone();
            items = items.child(
                div()
                    .id(("task", i))
                    .w(px(46.0))
                    .h(px(46.0))
                    .rounded_2xl()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(active, |d| d.bg(rgba(0xffffff14)))
                    .hover(|s| s.bg(rgba(0xffffff1f)))
                    .child(glyph.render(32.0))
                    .child(
                        div()
                            .absolute()
                            .bottom(px(2.0))
                            .h(px(3.0))
                            .rounded_full()
                            .when(!running.is_empty(), |d| d.w(px(if active { 16.0 } else { 6.0 })).bg(rgb(if active { ui::ACCENT } else { 0xc8c8d0 }))),
                    )
                    .tooltip(move |_, cx| cx.new(|_| Tooltip(name.clone().into())).into())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let running: Vec<usize> = this.windows.iter().filter(|w| w.key == key).map(|w| w.id).collect();
                        match running.last() {
                            None => this.open_key(&key, window, cx),
                            Some(&id) if this.focused() == Some(id) => this.minimize(id, cx),
                            Some(&id) => this.focus_window(id, window, cx),
                        }
                    })),
            );
        }

        let phone = self.phone.read(cx);
        let now = chrono::Local::now();
        let pill = |id: &'static str, open: bool| {
            div()
                .id(id)
                .h(px(40.0))
                .px_3()
                .flex_none()
                .rounded_full()
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .when(open, |d| d.bg(rgba(0xffffff26)))
                .when(!open, |d| d.hover(|s| s.bg(rgba(0xffffff14))))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };

        // What's playing: art, title and play/pause.
        let media = phone.playing.as_ref().filter(|p| !p.title.is_empty()).map(|playing| {
            pill("taskbar-media", false)
                .pl_1p5()
                .max_w(px(280.0))
                .child(self.media_art(28.0, cx))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().text_xs().font_weight(gpui::FontWeight::MEDIUM).truncate().child(playing.title.clone()))
                        .child(div().text_xs().text_color(rgb(ui::DIM)).truncate().child(playing.artist.clone())),
                )
                .child(
                    Self::media_button("taskbar-play", if playing.playing { "pause" } else { "play" }, 30.0, false)
                        .on_click(cx.listener(|this, _, _, cx| this.phone.update(cx, |phone, cx| phone.media(MediaAction::PlayPause, cx)))),
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_panel(Panel::Quick, cx)))
        });

        // Notifications: the apps they're from, and how many.
        let mut senders = div().flex().items_center().gap_1();
        let mut seen = Vec::new();
        for n in &phone.notifications {
            if seen.contains(&n.package) || seen.len() >= 3 {
                continue;
            }
            seen.push(n.package.clone());
            senders = senders.child(match &n.icon_path {
                Some(path) => img(PathBuf::from(path)).size(px(18.0)).object_fit(gpui::ObjectFit::Contain).into_any_element(),
                None => icon("bell", 16.0, ui::TEXT).into_any_element(),
            });
        }
        let sound_here = phone.audio.is_some() || phone.audio_starting;
        let sound = pill("taskbar-sound", sound_here)
            .child(icon("speaker_here", 18.0, if sound_here { ui::ACCENT } else { ui::DIM }))
            .tooltip(move |_, cx| cx.new(|_| Tooltip(if sound_here { "Phone sound: on this computer" } else { "Phone sound: on the phone" }.into())).into())
            .on_click(cx.listener(|this, _, _, cx| this.phone.update(cx, |p, cx| p.toggle_audio(cx))));
        let count = phone.notifications.len();
        let notifications = pill("taskbar-notifications", self.panel == Some(Panel::Notifications))
            .child(if count == 0 { icon("bell", 18.0, ui::TEXT).into_any_element() } else { senders.into_any_element() })
            .when(count > 0, |d| d.child(div().px_1p5().min_w(px(20.0)).h(px(20.0)).rounded_full().bg(rgb(ui::ACCENT)).text_color(rgb(ui::ON_ACCENT)).text_xs().flex().items_center().justify_center().child(count.to_string())))
            .tooltip(|_, cx| cx.new(|_| Tooltip("Notifications".into())).into())
            .on_click(cx.listener(|this, _, _, cx| this.toggle_panel(Panel::Notifications, cx)));

        // The phone's status and the clock.
        let quick = phone.quick.as_ref();
        let battery = phone.info.as_ref().map(|i| {
            let charging = i.power.starts_with("charging") || i.power.starts_with("full");
            div().flex().items_center().child(icon(if charging { "bolt" } else { "battery" }, 17.0, ui::TEXT)).child(div().text_sm().child(format!("{}%", i.battery)))
        });
        let status = pill("taskbar-status", self.panel == Some(Panel::Quick))
            .when(quick.is_some_and(|q| q.do_not_disturb), |d| d.child(icon("dnd", 17.0, ui::TEXT)))
            .when(quick.is_some_and(|q| q.airplane), |d| d.child(icon("airplane", 17.0, ui::TEXT)))
            .when(quick.is_some_and(|q| q.bluetooth), |d| d.child(icon("bluetooth", 17.0, ui::TEXT)))
            .when(quick.is_some_and(|q| q.wifi), |d| d.child(icon("wifi", 17.0, ui::TEXT)))
            .children(battery)
            .child(
                div()
                    .ml_1()
                    .flex()
                    .flex_col()
                    .items_end()
                    .child(div().text_sm().font_weight(gpui::FontWeight::MEDIUM).child(now.format("%H:%M").to_string()))
                    .child(div().text_xs().text_color(rgb(ui::DIM)).child(now.format("%a %-d %b").to_string())),
            )
            .tooltip(|_, cx| cx.new(|_| Tooltip("Quick settings".into())).into())
            .on_click(cx.listener(|this, _, _, cx| this.toggle_panel(Panel::Quick, cx)));

        div()
            .id("taskbar")
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(px(TASKBAR))
            .px_2()
            .bg(rgba(0x16171bf0))
            .border_t_1()
            .border_color(rgba(0xffffff14))
            .text_color(rgb(ui::TEXT))
            .flex()
            .items_center()
            .gap_1()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("all-apps")
                    .size(px(42.0))
                    .flex_none()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(self.launcher, |d| d.bg(rgba(0xffffff26)))
                    .hover(|s| s.bg(rgba(0xffffff1a)))
                    .child(icon("apps", 22.0, ui::TEXT))
                    .tooltip(|_, cx| cx.new(|_| Tooltip("All apps (⌘K)".into())).into())
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_launcher(window, cx))),
            )
            .child(div().w(px(1.0)).h(px(24.0)).mx_1().bg(rgba(0xffffff26)))
            .child(div().id("taskbar-apps").flex_1().min_w_0().overflow_x_scroll().child(items))
            .children(media)
            .child(sound)
            .child(notifications)
            .child(status)
    }

    fn panel_frame(id: &'static str) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .absolute()
            .right(px(8.0))
            .bottom(px(TASKBAR + 8.0))
            .w(px(PANEL_WIDTH))
            .p_3()
            .rounded_3xl()
            .bg(ui::glass())
            .border_1()
            .border_color(rgba(0xffffff14))
            .shadow_2xl()
            .text_color(rgb(ui::TEXT))
            .flex()
            .flex_col()
            .gap_3()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }

    fn media_card(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let phone = self.phone.read(cx);
        let playing = phone.playing.as_ref().filter(|p| !p.title.is_empty())?;
        let app = self.apps.iter().find(|a| a.package == playing.package).map(|a| a.name.clone()).unwrap_or_default();
        let package = playing.package.clone();
        let time = |ms: u64| format!("{}:{:02}", ms / 60000, ms / 1000 % 60);
        let progress = match (phone.position_ms(), playing.duration_ms) {
            (Some(position), Some(duration)) => Some(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(rgb(ui::DIM))
                    .child(time(position))
                    .child(ui::slider("media-seek", position as f32 / duration.max(1) as f32, false, {
                        let phone = self.phone.clone();
                        move |fraction, _, cx| phone.update(cx, |phone, cx| phone.seek(fraction, cx))
                    }))
                    .child(time(duration))
                    .into_any_element(),
            ),
            (Some(position), None) => Some(div().text_xs().text_color(rgb(ui::DIM)).child(time(position)).into_any_element()),
            _ => None,
        };
        Some(
            div()
                .p_3()
                .rounded_2xl()
                .bg(rgb(ui::PANEL))
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .id("media-open")
                        .flex()
                        .items_center()
                        .gap_3()
                        .cursor_pointer()
                        .child(self.media_art(56.0, cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().text_base().font_weight(gpui::FontWeight::MEDIUM).truncate().child(playing.title.clone()))
                                .child(div().text_sm().text_color(rgb(0xc8c8d0)).truncate().child(playing.artist.clone()))
                                .child(div().text_xs().text_color(rgb(ui::DIM)).truncate().child(app)),
                        )
                        .tooltip(|_, cx| cx.new(|_| Tooltip("Open the app".into())).into())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.panel = None;
                            this.open_app(&package, window, cx);
                        })),
                )
                .children(progress)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_4()
                        .child(Self::media_button("media-previous", "skip_previous", 38.0, false).on_click(cx.listener(|this, _, _, cx| this.phone.update(cx, |p, cx| p.media(MediaAction::Previous, cx)))))
                        .child(
                            Self::media_button("media-play", if playing.playing { "pause" } else { "play" }, 46.0, true)
                                .on_click(cx.listener(|this, _, _, cx| this.phone.update(cx, |p, cx| p.media(MediaAction::PlayPause, cx)))),
                        )
                        .child(Self::media_button("media-next", "skip_next", 38.0, false).on_click(cx.listener(|this, _, _, cx| this.phone.update(cx, |p, cx| p.media(MediaAction::Next, cx))))),
                ),
        )
    }

    fn quick_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let media = self.media_card(cx).map(|card| card.into_any_element());
        let phone = self.phone.read(cx);
        let caps = phone.info.as_ref().map(|i| device_capabilities(i.sdk));
        let mut panel = Self::panel_frame("quick-panel").children(media);
        let Some(quick) = phone.quick.clone() else { return panel.child(div().p_6().text_sm().text_center().text_color(rgb(ui::DIM)).child("Reading the phone's settings…")) };
        let tiles: [(QuickToggle, &str, &str, bool, bool); 10] = [
            (QuickToggle::Wifi, "wifi", "Wi-Fi", quick.wifi, true),
            (QuickToggle::Bluetooth, "bluetooth", "Bluetooth", quick.bluetooth, true),
            (QuickToggle::MobileData, "signal", "Mobile data", quick.mobile_data, true),
            (QuickToggle::Airplane, "airplane", "Airplane mode", quick.airplane, true),
            (QuickToggle::DoNotDisturb, "dnd", "Do Not Disturb", quick.do_not_disturb, caps.is_none_or(|c| c.do_not_disturb)),
            (QuickToggle::DarkMode, "moon", "Dark theme", quick.dark_mode, caps.is_none_or(|c| c.dark_mode)),
            (QuickToggle::Location, "location", "Location", quick.location, true),
            (QuickToggle::AutoRotate, "rotate", "Auto-rotate", quick.auto_rotate, true),
            (QuickToggle::BatterySaver, "battery_saver", "Battery saver", quick.battery_saver, true),
            (QuickToggle::StayAwake, "coffee", "Stay awake", quick.stay_awake, true),
        ];
        let mut grid = div().flex().flex_wrap().gap_2();
        for (i, (toggle, glyph, label, on, available)) in tiles.into_iter().enumerate() {
            grid = grid.child(
                div()
                    .id(("qs", i))
                    .w(px((PANEL_WIDTH - 24.0 - 8.0) / 2.0 - 1.0))
                    .h(px(52.0))
                    .px_3()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .bg(rgb(if on { ui::ACCENT } else { 0x33343a }))
                    .text_color(rgb(if on { ui::ON_ACCENT } else { ui::TEXT }))
                    .when(available, |d| d.cursor_pointer().hover(|s| s.opacity(0.88)))
                    .when(!available, |d| d.opacity(0.4))
                    .child(icon(glyph, 20.0, if on { ui::ON_ACCENT } else { ui::TEXT }))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_sm().font_weight(gpui::FontWeight::MEDIUM).truncate().child(label))
                            .child(div().text_xs().opacity(0.8).child(if on { "On" } else { "Off" })),
                    )
                    .when(available, |d| d.on_click(cx.listener(move |this, _, _, cx| this.phone.update(cx, |p, cx| p.toggle(toggle, cx))))),
            );
        }
        let slider_row = |id: &'static str, glyph: &'static str, level: Level| {
            let value = phone.level(level);
            let entity = self.phone.clone();
            div()
                .flex()
                .items_center()
                .gap_3()
                .px_2()
                .child(icon(glyph, 20.0, ui::DIM))
                .child(ui::slider(id, value, true, move |fraction, _, cx| entity.update(cx, |p, cx| p.set_level(level, fraction, cx))))
        };
        let media_muted = phone.level(Level::Volume(VolumeStream::Media)) == 0.0;
        let (here, starting) = (phone.audio.is_some(), phone.audio_starting);
        let sound_note = phone.audio_error.clone();
        let sound = div()
            .id("qs-sound")
            .h(px(52.0))
            .px_3()
            .rounded_full()
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .hover(|s| s.opacity(0.88))
            .bg(rgb(if here { ui::ACCENT } else { 0x33343a }))
            .text_color(rgb(if here { ui::ON_ACCENT } else { ui::TEXT }))
            .child(icon("speaker_here", 20.0, if here { ui::ON_ACCENT } else { ui::TEXT }))
            .child(
                div().min_w_0().flex().flex_col().child(div().text_sm().font_weight(gpui::FontWeight::MEDIUM).child("Phone sound on this computer")).child(
                    div().text_xs().opacity(0.8).truncate().child(if starting {
                        "Starting…".to_string()
                    } else if here {
                        "On · the phone is quiet".to_string()
                    } else {
                        sound_note.unwrap_or_else(|| "Off".into())
                    }),
                ),
            )
            .on_click(cx.listener(|this, _, _, cx| this.phone.update(cx, |p, cx| p.toggle_audio(cx))));
        panel = panel
            .child(grid)
            .child(sound)
            .child(slider_row("brightness", "sun", Level::Brightness))
            .child(slider_row("volume", if media_muted { "volume_off" } else { "volume" }, Level::Volume(VolumeStream::Media)));
        let battery = phone.info.as_ref().map(|i| format!("{} · {}%", self.device_name, i.battery)).unwrap_or_else(|| self.device_name.clone());
        panel.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .child(div().flex_1().text_xs().text_color(rgb(ui::DIM)).truncate().child(battery))
                .child(
                    ui::icon_button("qs-settings", "settings", true)
                        .tooltip(|_, cx| cx.new(|_| Tooltip("Settings".into())).into())
                        .on_click(cx.listener(|this, _, window, cx| this.open_settings(Section::Network, window, cx))),
                ),
        )
    }

    fn ago(time: u64) -> String {
        if time == 0 {
            return String::new();
        }
        let now = chrono::Local::now().timestamp_millis().max(0) as u64;
        let minutes = now.saturating_sub(time) / 60_000;
        match minutes {
            0 => "now".into(),
            1..=59 => format!("{minutes} min"),
            60..=1439 => format!("{} h", minutes / 60),
            _ => chrono::DateTime::from_timestamp_millis(time as i64).map(|t| t.with_timezone(&chrono::Local).format("%-d %b").to_string()).unwrap_or_default(),
        }
    }

    /// A notification card: in the panel (with its buttons) or as a toast.
    fn notification_card(&self, n: &PhoneNotification, toast: bool, buddy: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let id = SharedString::from(format!("{}{}", if toast { "toast:" } else { "n:" }, n.key));
        let glyph = n.icon_path.clone().map(|p| Icon::Image(p.into())).unwrap_or(Icon::Glyph("bell", 0x3e4759, 0xdae2f9));
        let (open_key, dismiss_key) = (n.key.clone(), n.key.clone());
        let mut header = div().flex().items_center().gap_1().text_xs().text_color(rgb(ui::DIM)).child(div().truncate().child(n.app_name.clone()));
        let ago = Self::ago(n.time);
        if !ago.is_empty() {
            header = header.child("·").child(ago);
        }
        let mut body = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(header)
            .child(div().text_sm().font_weight(gpui::FontWeight::MEDIUM).truncate().child(n.title.clone()))
            .child(div().text_sm().text_color(rgb(0xc8c8d0)).line_clamp(if toast { 2 } else { 3 }).child(n.text.clone()));
        if !toast && buddy && !n.actions.is_empty() {
            let mut actions = div().pt_2().flex().flex_wrap().gap_1p5();
            for (i, action) in n.actions.iter().enumerate() {
                let (key, reply) = (n.key.clone(), action.reply);
                actions = actions.child(
                    div()
                        .id(SharedString::from(format!("action:{}:{i}", n.key)))
                        .px_3()
                        .py_1()
                        .rounded_full()
                        .bg(rgb(ui::TONAL))
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(0xdae2f9))
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.85))
                        .flex()
                        .items_center()
                        .gap_1()
                        .when(reply, |d| d.child(icon("reply", 13.0, 0xdae2f9)))
                        .child(action.title.clone())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            if reply {
                                this.start_reply(key.clone(), i as u32, window, cx);
                            } else {
                                let key = key.clone();
                                this.phone.update(cx, |p, cx| p.action(key, i as u32, None, cx));
                            }
                        })),
                );
            }
            body = body.child(actions);
        }
        if let Some(reply) = self.reply.as_ref().filter(|r| !toast && r.key == n.key) {
            let typed = if reply.text.is_empty() { div().text_color(rgb(ui::DIM)).child("Type a reply · Enter sends · Esc cancels") } else { div().child(format!("{}▏", reply.text)) };
            body = body.child(
                div()
                    .mt_2()
                    .pl_3()
                    .pr_1()
                    .h(px(38.0))
                    .rounded_full()
                    .bg(rgb(0x1f2024))
                    .border_1()
                    .border_color(rgb(ui::ACCENT))
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .child(div().flex_1().min_w_0().truncate().child(typed))
                    .child(Self::media_button("reply-send", "send", 30.0, true).on_click(cx.listener(|this, _, _, cx| this.send_reply(cx)))),
            );
        }
        div()
            .id(id)
            .group("card")
            .relative()
            .p_3()
            .rounded_2xl()
            .bg(rgb(if toast { 0x2a2b30 } else { ui::PANEL }))
            .when(toast, |d| d.shadow_2xl().border_1().border_color(rgba(0xffffff14)))
            .hover(|s| s.bg(rgb(0x33343a)))
            .cursor_pointer()
            .flex()
            .gap_3()
            .child(glyph.render(34.0))
            .child(body)
            .when(toast || buddy, |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("dismiss:{}{}", if toast { "t" } else { "" }, n.key)))
                        .absolute()
                        .top_1()
                        .right_1()
                        .size(px(26.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .invisible()
                        .group_hover("card", |s| s.visible())
                        .hover(|s| s.bg(rgba(0xffffff1f)))
                        .child(icon("close", 14.0, ui::DIM))
                        .tooltip(move |_, cx| cx.new(|_| Tooltip(if toast { "Hide" } else { "Clear" }.into())).into())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if toast {
                                this.toasts.retain(|t| t.key != dismiss_key);
                                cx.notify();
                            } else {
                                let key = dismiss_key.clone();
                                this.phone.update(cx, |p, cx| p.dismiss(key, cx));
                            }
                        })),
                )
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| this.open_notification(open_key.clone(), window, cx)))
    }

    fn notifications_panel(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let phone = self.phone.read(cx);
        let (buddy_state, notifications) = (phone.buddy, phone.notifications.clone());
        let buddy = buddy_state == Some(BuddyState::Ready);
        let max = f32::from(Self::area(window).size.height) - 40.0;
        let mut panel = Self::panel_frame("notifications-panel").max_h(px(max)).child(
            div()
                .px_1()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().text_lg().child("Notifications"))
                .when(buddy && !notifications.is_empty(), |d| {
                    d.child(button("clear-all", "Clear all").child(icon("clear_all", 16.0, 0xdae2f9)).on_click(cx.listener(|this, _, _, cx| {
                        let keys: Vec<String> = this.phone.read(cx).notifications.iter().map(|n| n.key.clone()).collect();
                        this.phone.update(cx, |p, cx| keys.into_iter().for_each(|k| p.dismiss(k, cx)));
                    })))
                }),
        );
        if let Some(state) = buddy_state.filter(|s| *s != BuddyState::Ready) {
            let (title, action) = match state {
                BuddyState::NotInstalled => ("Get more from notifications", "Install"),
                BuddyState::Outdated => ("Tether Buddy has an update", "Update"),
                _ => ("Tether Buddy is turned off", "Turn on"),
            };
            panel = panel.child(
                div()
                    .p_3()
                    .rounded_2xl()
                    .bg(rgb(ui::SELECTED))
                    .flex()
                    .gap_3()
                    .child(icon("buddy", 26.0, 0xd6e3ff))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_sm().font_weight(gpui::FontWeight::MEDIUM).child(title))
                            .child(div().text_xs().text_color(rgb(0xc6d3f0)).child("Tether Buddy, a small companion app on the phone, opens the exact chat, adds Reply and other buttons, clears notifications and shows album art."))
                            .child(div().pt_1().flex().child(ui::filled_button("buddy-install", action, false).on_click(cx.listener(|this, _, _, cx| {
                                this.show_notice("Installing Tether Buddy… the phone may ask you to allow it", cx);
                                let task = this.phone.update(cx, |p, cx| p.install_buddy(cx));
                                cx.spawn(async move |this, cx| {
                                    let result = task.await;
                                    let _ = this.update(cx, |this, cx| match result {
                                        Ok(()) => this.show_notice("Tether Buddy is ready", cx),
                                        Err(e) => this.show_notice(&format!("Couldn't install Tether Buddy: {e}"), cx),
                                    });
                                })
                                .detach();
                            })))),
                    ),
            );
        }
        let mut list = div().id("notification-list").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_1p5();
        for n in &notifications {
            list = list.child(self.notification_card(n, false, buddy, cx));
        }
        if notifications.is_empty() {
            list = list.child(div().py_8().flex().flex_col().items_center().gap_2().text_sm().text_color(rgb(ui::DIM)).child(icon("bell", 28.0, ui::DIM)).child("No notifications"));
        }
        panel.child(list)
    }

    /// New notifications and short messages, above the taskbar's right end.
    fn toast_stack(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let buddy = self.phone.read(cx).buddy_ready();
        let mut stack = div().absolute().right(px(8.0)).bottom(px(TASKBAR + 8.0)).w(px(360.0)).flex().flex_col().gap_2().occlude();
        for n in self.toasts.clone().iter().rev() {
            // Slides in from the side.
            let card = div().relative().child(self.notification_card(n, true, buddy, cx));
            stack = stack.child(card.with_animation(SharedString::from(format!("toast-{}", n.key)), slide(), |d, t| d.left(px((1.0 - t) * 48.0)).opacity(t)));
        }
        if let Some(notice) = &self.notice {
            stack = stack.child(
                div()
                    .relative()
                    .px_4()
                    .py_2p5()
                    .rounded_2xl()
                    .bg(rgb(0xe3e2e6))
                    .text_color(rgb(0x1b1b1f))
                    .text_sm()
                    .shadow_lg()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon("info", 16.0, 0x284777))
                    .child(notice.clone())
                    .with_animation(SharedString::from(format!("notice-{notice}")), slide(), |d, t| d.left(px((1.0 - t) * 48.0)).opacity(t)),
            );
        }
        stack
    }
}

impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focused();
        let windows: Vec<AnyElement> = self.windows.iter().filter(|w| !w.minimized).map(|w| self.window_frame(w, focused == Some(w.id), cx).into_any_element()).collect();
        let (_, from, to) = WALLPAPERS[self.saved.wallpaper.min(WALLPAPERS.len() - 1)];
        div()
            .id("desktop")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(linear_gradient(135.0, linear_color_stop(rgb(from), 0.0), linear_color_stop(rgb(to), 1.0)))
            .text_color(rgb(ui::TEXT))
            .on_key_down(cx.listener(Self::key_down))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| this.drop_files(paths, window, cx)))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let keystroke = &event.keystroke;
                if keystroke.modifiers.alt && keystroke.key == "tab" {
                    this.switch(keystroke.modifiers.shift, cx);
                    cx.stop_propagation();
                } else if this.switcher.is_some() && keystroke.key == "escape" {
                    this.switcher = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_modifiers_changed(cx.listener(|this, event: &gpui::ModifiersChangedEvent, window, cx| {
                if !event.modifiers.alt {
                    if let Some(picked) = this.switcher.take() {
                        if let Some(id) = this.windows.iter().rev().nth(picked).map(|w| w.id) {
                            this.focus_window(id, window, cx);
                        }
                        cx.notify();
                    }
                }
            }))
            .child(self.drag_listener(cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    // A click on the desktop itself: close panels, clear the selection.
                    this.launcher = false;
                    this.panel = None;
                    this.reply = None;
                    this.selected_icon = None;
                    window.focus(&this.focus, cx);
                    cx.notify();
                }),
            )
            .child(self.desktop_icons(window, cx))
            .children(self.snap.map(|b| div().absolute().left(b.origin.x + px(6.0)).top(b.origin.y + px(6.0)).w(b.size.width - px(12.0)).h(b.size.height - px(12.0)).rounded_2xl().bg(rgba(0xa8c7fa26)).border_2().border_color(rgba(0xa8c7fa99))))
            .children(windows)
            .child(self.taskbar(cx))
            .when(self.panel.is_none(), |d| d.child(self.toast_stack(cx)))
            .when(self.panel == Some(Panel::Quick), |d| d.child(ui::rise("quick-in", self.quick_panel(cx), 18.0)))
            .when(self.panel == Some(Panel::Notifications), |d| d.child(ui::rise("notifications-in", self.notifications_panel(window, cx), 18.0)))
            .when(self.launcher, |d| d.child(ui::rise("launcher-in", self.launcher_panel(cx), 24.0)))
            .children(self.switcher.map(|picked| ui::rise("switcher-in", self.switcher_panel(picked), 0.0)))
    }
}

/// How things move in: quick, easing out.
fn slide() -> gpui::Animation {
    gpui::Animation::new(Duration::from_millis(200)).with_easing(gpui::ease_out_quint())
}

/// A phone window popped out of the desktop into a window of its own.
pub struct Detached {
    video: Entity<VideoView>,
    title: SharedString,
    icon: Icon,
    key: String,
    package: Option<String>,
    desktop: WeakEntity<Desktop>,
    desktop_window: Option<AnyWindowHandle>,
}

impl Render for Detached {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let video = self.video.clone();
        let nav = |id: &'static str, glyph: &'static str, key: NavKey| {
            let video = video.clone();
            Desktop::caption_button(id.into(), glyph).on_click(move |_, _, cx| video.read(cx).press(key))
        };
        let fps = self.video.read(cx).fps;
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(ui::WINDOW))
            .text_color(rgb(ui::TEXT))
            .child(
                div()
                    .h(px(CAPTION))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .bg(rgb(ui::TITLE))
                    .child(nav("back", "nav_back", NavKey::Back))
                    .child(nav("home", "nav_home", NavKey::Home))
                    .child(nav("recents", "nav_recents", NavKey::Recents))
                    .child(div().flex_1().min_w_0().px_2().truncate().text_xs().text_color(rgb(ui::DIM)).child(if fps > 0.0 { format!("{fps:.0} fps") } else { String::new() }))
                    .when(self.desktop_window.is_some(), |d| d.child(
                        Desktop::caption_button("attach".into(), "laptop")
                            .tooltip(|_, cx| cx.new(|_| Tooltip("Back to the desktop".into())).into())
                            .on_click(cx.listener(|this, _, window, cx| {
                                let (desktop, video, title, icon, key, package) =
                                    (this.desktop.clone(), this.video.clone(), this.title.clone(), this.icon.clone(), this.key.clone(), this.package.clone());
                                if let Some(handle) = this.desktop_window {
                                    let _ = handle.update(cx, |_, window, cx| {
                                        let _ = desktop.update(cx, |desktop, cx| desktop.attach(video, title, icon, key, package, window, cx));
                                        window.activate_window();
                                    });
                                }
                                window.remove_window();
                            })),
                    )),
            )
            .child(div().flex_1().min_h_0().child(self.video.clone()))
    }
}

/// Opens the phone's screen (`package` None) or an app in a window of its own, outside any desktop.
pub fn open_phone_window(core: Arc<Core>, serial: String, package: Option<String>, title: String, cx: &mut gpui::App) {
    let (w, h) = if package.is_some() { (1000.0, 680.0) } else { (400.0, 860.0) };
    let bounds = Bounds::centered(None, size(px(w), px(h)), cx);
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone().into()), ..Default::default() }),
        window_min_size: Some(size(px(260.0), px(320.0))),
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        let scale = window.scale_factor();
        let display = if package.is_some() { (((w) * scale) as u32 & !1, ((h - CAPTION) * scale) as u32 & !1) } else { (0, 0) };
        let key = package.as_ref().map(|p| format!("app:{p}")).unwrap_or_else(|| Place::Phone.key().into());
        let video = cx.new(|cx| VideoView::new(core, serial, package.clone(), display, window, cx));
        cx.new(|_| Detached { video, title: title.into(), icon: Icon::Glyph("phone", 0x284777, 0xd6e3ff), key, package, desktop: WeakEntity::new_invalid(), desktop_window: None })
    })
    .detach_and_log_err(cx);
}

/// Opens Preview in a window of its own.
pub fn open_preview_window(file: PathBuf, siblings: Vec<PathBuf>, cx: &mut gpui::App) {
    let bounds = Bounds::centered(None, size(px(960.0), px(680.0)), cx);
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some("Preview".into()), ..Default::default() }),
        ..Default::default()
    };
    cx.open_window(options, move |_, cx| cx.new(|cx| PreviewView::new(file, siblings, cx))).detach_and_log_err(cx);
}

struct Tooltip(SharedString);

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px_3().py_1p5().rounded_lg().bg(rgb(0xe3e2e6)).text_xs().text_color(rgb(0x1b1b1f)).child(self.0.clone())
    }
}
