//! Prototype: Tether's own mirror view. The core's scrcpy client decodes the phone's screen and
//! this GPUI window draws it, with rounded corners and a toolbar, and sends input back.
//!
//!     cargo run --release -- [serial]
//!
//! Uses the same data folder as the Tether app (for its downloaded scrcpy and adb choice).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{
    div, img, prelude::*, px, rgb, size, App, Bounds, Context, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, RenderImage, ScrollDelta, ScrollEvent, SharedString, TitlebarOptions,
    Window, WindowBackgroundAppearance, WindowBounds, WindowOptions,
};
use gpui_platform::application;
use smallvec::smallvec;
use tether_core::client::{Client, Event, NavKey, Touch};
use tether_core::Core;

const TOOLBAR: f32 = 44.0;
const MARGIN: f32 = 12.0;
const CORNER: f32 = 22.0;
/// Caps the video's longer side: software decoding of the full resolution costs a lot of CPU.
const MAX_SIZE: u32 = 1600;

/// What the video thread hands to the UI: the newest picture, or that the stream ended.
#[derive(Default)]
struct Inbox {
    image: Option<Arc<RenderImage>>,
    closed: Option<Option<String>>,
    frames: u32,
}

struct Mirror {
    client: Arc<Client>,
    inbox: Arc<Mutex<Inbox>>,
    name: SharedString,
    image: Option<Arc<RenderImage>>,
    /// Where the video is drawn, in window coordinates, to map the mouse onto the phone.
    video: Bounds<Pixels>,
    pressed: bool,
    status: SharedString,
    fps: (Instant, u32),
    focus: FocusHandle,
}

impl Mirror {
    fn new(client: Arc<Client>, inbox: Arc<Mutex<Inbox>>, name: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Pick up new frames as they arrive (the decoder runs on its own thread).
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(4)).await;
            let alive = this.update_in(cx, |this, window, cx| this.poll(window, cx));
            if alive.is_err() {
                break;
            }
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Mirror {
            client,
            inbox,
            name: name.into(),
            image: None,
            video: Bounds::default(),
            pressed: false,
            status: "Connecting…".into(),
            fps: (Instant::now(), 0),
            focus,
        }
    }

    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (image, closed, frames) = {
            let mut inbox = self.inbox.lock().unwrap();
            (inbox.image.take(), inbox.closed.take(), std::mem::take(&mut inbox.frames))
        };
        if let Some(image) = image {
            // Each frame is a new texture; free the last one or the atlas fills up.
            if let Some(old) = self.image.replace(image) {
                let _ = window.drop_image(old);
            }
            cx.notify();
        }
        self.fps.1 += frames;
        let elapsed = self.fps.0.elapsed();
        if elapsed >= Duration::from_secs(1) {
            let (w, h) = self.client.size();
            self.status = format!("{w}×{h} · {:.0} fps", self.fps.1 as f32 / elapsed.as_secs_f32()).into();
            self.fps = (Instant::now(), 0);
            cx.notify();
        }
        if let Some(reason) = closed {
            self.status = reason.unwrap_or_else(|| "Disconnected".into()).into();
            cx.notify();
        }
    }

    /// The video's rectangle: as large as fits below the toolbar, keeping the phone's shape.
    fn layout(&mut self, viewport: gpui::Size<Pixels>) {
        let (w, h) = self.client.size();
        let (w, h) = if w == 0 { (9.0, 19.5) } else { (w as f32, h as f32) };
        let area_w = f32::from(viewport.width) - 2.0 * MARGIN;
        let area_h = f32::from(viewport.height) - TOOLBAR - 2.0 * MARGIN;
        let scale = (area_w / w).min(area_h / h).max(0.0);
        let (vw, vh) = (w * scale, h * scale);
        let x = (f32::from(viewport.width) - vw) / 2.0;
        let y = TOOLBAR + MARGIN + (area_h - vh) / 2.0;
        self.video = Bounds::new(Point::new(px(x), px(y)), size(px(vw), px(vh)));
    }

    /// A window position in video pixels.
    fn to_phone(&self, position: Point<Pixels>) -> (f32, f32) {
        let (w, h) = self.client.size();
        let x = (f32::from(position.x) - f32::from(self.video.origin.x)) / f32::from(self.video.size.width) * w as f32;
        let y = (f32::from(position.y) - f32::from(self.video.origin.y)) / f32::from(self.video.size.height) * h as f32;
        (x, y)
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, _: &mut Window, _: &mut Context<Self>) {
        let (x, y) = self.to_phone(event.position);
        self.pressed = true;
        self.client.touch(Touch::Down, x, y);
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        if self.pressed {
            let (x, y) = self.to_phone(event.position);
            // Released outside the phone: end the touch at its edge so Android doesn't keep it down.
            let (w, h) = self.client.size();
            self.client.touch(Touch::Up, x.clamp(0.0, w as f32 - 1.0), y.clamp(0.0, h as f32 - 1.0));
            self.pressed = false;
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, _: &mut Context<Self>) {
        if self.pressed && event.pressed_button == Some(MouseButton::Left) {
            let (x, y) = self.to_phone(event.position);
            self.client.touch(Touch::Move, x, y);
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, _: &mut Context<Self>) {
        let (x, y) = self.to_phone(event.position);
        let (dx, dy) = match event.delta {
            ScrollDelta::Lines(lines) => (lines.x, lines.y),
            // Trackpads report pixels; about 40 make one wheel click.
            ScrollDelta::Pixels(pixels) => (f32::from(pixels.x) / 40.0, f32::from(pixels.y) / 40.0),
        };
        self.client.scroll(x, y, -dx, dy);
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, _: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let keycode = match keystroke.key.as_str() {
            "escape" => Some(4),     // Back
            "backspace" => Some(67), // DEL
            "delete" => Some(112),   // FORWARD_DEL
            "enter" => Some(66),
            "tab" => Some(61),
            "left" => Some(21),
            "right" => Some(22),
            "up" => Some(19),
            "down" => Some(20),
            "home" => Some(122), // MOVE_HOME
            "end" => Some(123),  // MOVE_END
            _ => None,
        };
        if let Some(keycode) = keycode {
            self.client.key(keycode);
        } else if !keystroke.modifiers.platform && !keystroke.modifiers.control {
            if let Some(text) = &keystroke.key_char {
                self.client.text(text);
            }
        }
    }
}

impl Render for Mirror {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.layout(window.viewport_size());
        let video = self.video;
        let client = self.client.clone();
        let nav = move |label: &'static str, key: NavKey| {
            let client = client.clone();
            div()
                .id(label)
                .px_3()
                .py_1()
                .rounded_md()
                .bg(rgb(0x3a3a3c))
                .hover(|s| s.bg(rgb(0x4a4a4c)))
                .cursor_pointer()
                .text_sm()
                .child(label)
                .on_click(move |_, _, _| client.press(key))
        };

        let screen = match &self.image {
            Some(image) => img(image.clone()).size_full().rounded(px(CORNER)).into_any_element(),
            None => div().size_full().rounded(px(CORNER)).bg(rgb(0x111111)).into_any_element(),
        };

        div()
            .id("mirror")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .bg(rgb(0x1c1c1e))
            .text_color(rgb(0xf2f2f7))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_scroll(cx.listener(Self::scroll))
            .on_key_down(cx.listener(Self::key_down))
            // Right click is Back and middle click Home, as in scrcpy.
            .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, _| this.client.press(NavKey::Back)))
            .on_mouse_down(MouseButton::Middle, cx.listener(|this, _, _, _| this.client.press(NavKey::Home)))
            .child(
                // Leaves room for the window buttons on macOS, where the title bar is transparent.
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(TOOLBAR))
                    .pl(px(if cfg!(target_os = "macos") { 84.0 } else { 12.0 }))
                    .pr_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(self.name.clone()))
                            .child(div().text_xs().text_color(rgb(0x8e8e93)).truncate().child(self.status.clone())),
                    )
                    .child(nav("Back", NavKey::Back))
                    .child(nav("Home", NavKey::Home))
                    .child(nav("Recents", NavKey::Recents)),
            )
            .child(
                div()
                    .absolute()
                    .left(video.origin.x)
                    .top(video.origin.y)
                    .w(video.size.width)
                    .h(video.size.height)
                    .rounded(px(CORNER))
                    .shadow_lg()
                    .child(screen),
            )
    }
}

fn data_dir() -> std::path::PathBuf {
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
    let core = Core::new(data_dir().to_string_lossy().into());
    let devices = core.devices().unwrap_or_else(|e| fail(&e.to_string()));
    let wanted = std::env::args().nth(1);
    let Some(device) = devices.into_iter().find(|d| d.state == "device" && wanted.as_ref().is_none_or(|w| *w == d.serial)) else {
        fail("No phone connected (or not the one asked for).")
    };
    let name = core.device_info(device.serial.clone()).map(|i| i.model).unwrap_or_else(|_| device.model.clone());

    let inbox = Arc::new(Mutex::new(Inbox::default()));
    let client = {
        let inbox = inbox.clone();
        core.start_client(&device.serial, MAX_SIZE, move |event| match event {
            Event::Frame(mut frame) => {
                // GPUI's images are BGRA.
                for pixel in frame.rgba.as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2);
                }
                let Some(buffer) = image::RgbaImage::from_raw(frame.width, frame.height, frame.rgba) else { return };
                let image = Arc::new(RenderImage::new(smallvec![image::Frame::new(buffer)]));
                let mut inbox = inbox.lock().unwrap();
                inbox.image = Some(image);
                inbox.frames += 1;
            }
            Event::Closed(reason) => inbox.lock().unwrap().closed = Some(reason),
        })
    };
    let client = Arc::new(client.unwrap_or_else(|e| fail(&e.to_string())));

    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(460.0), px(940.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some(name.clone().into()), appears_transparent: true, traffic_light_position: Some(Point::new(px(14.0), px(15.0))) }),
            window_background: WindowBackgroundAppearance::Opaque,
            window_min_size: Some(size(px(300.0), px(400.0))),
            ..Default::default()
        };
        let (client, inbox, name) = (client.clone(), inbox.clone(), name.clone());
        cx.open_window(options, move |window, cx| cx.new(|cx| Mirror::new(client, inbox, name, window, cx))).detach_and_log_err(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}

fn fail(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(1);
}
