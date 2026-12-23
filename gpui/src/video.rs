//! A live view of the phone's screen or of an app on its own virtual display, with input. Each one
//! runs its own scrcpy client; closing the view stops it (and, for an app, its display).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, img, prelude::*, px, rgb, Bounds, Context, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, PinchEvent, Pixels, Point, RenderImage, ScrollDelta, ScrollEvent, SharedString, TouchPhase, Window,
};
use smallvec::smallvec;
use tether_core::client::{Client, Event, NavKey, Options, Picture, Touch};
use tether_core::Core;

/// What the video thread hands over: the newest picture, or that the stream ended.
#[derive(Default)]
struct Inbox {
    picture: Option<Picture>,
    closed: Option<Option<String>>,
    frames: u32,
}

enum Shown {
    #[cfg(target_os = "macos")]
    Gpu(objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>),
    Image(Arc<RenderImage>),
}

/// Two fingers held on the phone, from a trackpad pinch or a modifier-drag. In video pixels.
struct Pinch {
    fingers: [(f32, f32); 2],
    /// A trackpad pinch: its centre and half the distance between the fingers.
    trackpad: Option<((f32, f32), f32)>,
    last: Instant,
}

/// Ids of the two fingers (any but scrcpy's own, which count down from u64::MAX).
const FINGERS: [u64; 2] = [1, 2];

/// Two fingers `spread` either side of `center`, on a diagonal.
fn around(center: (f32, f32), spread: f32) -> [(f32, f32); 2] {
    let d = spread * std::f32::consts::FRAC_1_SQRT_2;
    [(center.0 - d, center.1 + d), (center.0 + d, center.1 - d)]
}

/// How far from the centre a trackpad pinch starts, and how close and far it can go, for a video
/// of `size`. Past those the fingers lift and start over, so one long pinch keeps zooming.
fn spreads(size: (u32, u32)) -> (f32, f32, f32) {
    let side = size.0.min(size.1) as f32;
    (side * 0.18, side * 0.05, side * 0.45)
}

/// Decode new windows in software (OpenH264) instead of on the GPU: Settings ▸ Desktop.
pub static SOFTWARE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub struct VideoView {
    client: Option<Arc<Client>>,
    inbox: Arc<Mutex<Inbox>>,
    shown: Option<Shown>,
    /// Where the view was laid out, written while painting, to map the mouse onto the phone.
    bounds: Rc<Cell<Bounds<Pixels>>>,
    /// An app's virtual display follows the view's size (in device pixels).
    flex: bool,
    display_size: (u32, u32),
    resize_since: Option<((u32, u32), Instant)>,
    pressed: bool,
    pinch: Option<Pinch>,
    pub status: SharedString,
    pub fps: f32,
    fps_count: (Instant, u32),
    pub closed: bool,
    focus: FocusHandle,
}

impl VideoView {
    /// Starts showing the phone (no app) or `app` on a new display of `size` (device pixels).
    pub fn new(core: Arc<Core>, serial: String, app: Option<String>, size: (u32, u32), window: &mut Window, cx: &mut Context<Self>) -> Self {
        let inbox = Arc::new(Mutex::new(Inbox::default()));
        let dpi = (160.0 * window.scale_factor()).round() as u32;
        let options = Options {
            max_size: 0,
            display: app.as_ref().map(|_| (size.0, size.1, dpi)),
            app: app.clone(),
            software: SOFTWARE.load(std::sync::atomic::Ordering::Relaxed) || std::env::var_os("TETHER_SOFTWARE_DECODING").is_some(),
        };
        // Connecting takes a second or two (pushing and starting the server): do it off the UI.
        {
            let inbox = inbox.clone();
            cx.spawn(async move |this, cx| {
                let started = cx
                    .background_executor()
                    .spawn(async move {
                        let sink = inbox.clone();
                        core.start_client(&serial, &options, move |event| {
                            let mut inbox = sink.lock().unwrap();
                            match event {
                                Event::Frame(picture) => {
                                    inbox.picture = Some(picture);
                                    inbox.frames += 1;
                                }
                                Event::Closed(reason) => inbox.closed = Some(reason),
                            }
                        })
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    match started {
                        Ok(client) => {
                            this.client = Some(Arc::new(client));
                            this.status = "".into();
                        }
                        Err(e) => {
                            this.status = e.to_string().into();
                            this.closed = true;
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        // Pick up frames as they arrive (the decoder runs on its own thread).
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(4)).await;
            if this.update_in(cx, |this, window, cx| this.poll(window, cx)).is_err() {
                break;
            }
        })
        .detach();
        VideoView {
            client: None,
            inbox,
            shown: None,
            bounds: Rc::new(Cell::new(Bounds::default())),
            flex: app.is_some(),
            display_size: size,
            resize_since: None,
            pressed: false,
            pinch: None,
            status: "Connecting…".into(),
            fps: 0.0,
            fps_count: (Instant::now(), 0),
            closed: false,
            focus: cx.focus_handle(),
        }
    }

    /// True once connecting has worked or failed.
    pub fn settled(&self) -> bool {
        self.client.is_some() || self.closed
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// The video's size in pixels, once frames come.
    pub fn video_size(&self) -> Option<(u32, u32)> {
        self.client.as_ref().map(|c| c.size()).filter(|s| s.0 > 0 && s.1 > 0)
    }

    /// The app window's virtual display on the phone, once its client has started.
    pub fn display_id(&self) -> Option<u32> {
        self.client.as_ref()?.display_id()
    }

    pub fn press(&self, key: NavKey) {
        if let Some(client) = &self.client {
            client.press(key);
        }
    }

    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (picture, closed, frames) = {
            let mut inbox = self.inbox.lock().unwrap();
            (inbox.picture.take(), inbox.closed.take(), std::mem::take(&mut inbox.frames))
        };
        if let Some(picture) = picture {
            let shown = match picture {
                #[cfg(target_os = "macos")]
                Picture::Gpu(buffer) => Shown::Gpu(buffer.0),
                Picture::Rgba(mut frame) => {
                    // GPUI's images are BGRA.
                    for pixel in frame.rgba.as_chunks_mut::<4>().0 {
                        pixel.swap(0, 2);
                    }
                    match image::RgbaImage::from_raw(frame.width, frame.height, frame.rgba) {
                        Some(buffer) => Shown::Image(Arc::new(RenderImage::new(smallvec![image::Frame::new(buffer)]))),
                        None => return,
                    }
                }
            };
            // Each software frame is a new texture; free the last one or the atlas fills up.
            if let Some(Shown::Image(old)) = self.shown.replace(shown) {
                let _ = window.drop_image(old);
            }
            cx.notify();
        }
        self.fps_count.1 += frames;
        let elapsed = self.fps_count.0.elapsed();
        if elapsed >= Duration::from_secs(1) {
            self.fps = self.fps_count.1 as f32 / elapsed.as_secs_f32();
            self.fps_count = (Instant::now(), 0);
            cx.notify();
        }
        if let Some(reason) = closed {
            self.status = reason.unwrap_or_else(|| "Disconnected".into()).into();
            self.closed = true;
            cx.notify();
        }
        // A trackpad pinch whose end never came (the pointer left, say): lift the fingers.
        if self.pinch.as_ref().is_some_and(|p| p.trackpad.is_some() && p.last.elapsed() > Duration::from_millis(800)) {
            self.lift_fingers();
        }
        self.follow_size(window);
    }

    /// Puts two fingers down, or moves them there if they already are.
    fn put_fingers(&mut self, fingers: [(f32, f32); 2], trackpad: Option<((f32, f32), f32)>) {
        let Some(client) = &self.client else { return };
        let action = if self.pinch.is_some() { Touch::Move } else { Touch::Down };
        for (id, (x, y)) in FINGERS.into_iter().zip(fingers) {
            client.finger(id, action, x, y);
        }
        self.pinch = Some(Pinch { fingers, trackpad, last: Instant::now() });
    }

    fn lift_fingers(&mut self) {
        let (Some(pinch), Some(client)) = (self.pinch.take(), &self.client) else { return };
        for (id, (x, y)) in FINGERS.into_iter().zip(pinch.fingers) {
            client.finger(id, Touch::Up, x, y);
        }
    }

    /// Modifier-drag: one finger under the mouse, the other mirrored through the middle of the
    /// screen, as in scrcpy.
    fn mirrored(&self, position: Point<Pixels>) -> Option<[(f32, f32); 2]> {
        let (x, y) = self.to_phone(position)?;
        let (_, size) = self.video_rect()?;
        Some([(x, y), (size.0 as f32 - x, size.1 as f32 - y)])
    }

    /// A trackpad pinch: two fingers around the pointer that move apart or together.
    fn trackpad_pinch(&mut self, event: &PinchEvent, _: &mut Window, _: &mut Context<Self>) {
        if self.pressed || self.pinch.as_ref().is_some_and(|p| p.trackpad.is_none()) {
            return;
        }
        if matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            return self.lift_fingers();
        }
        // Nothing until it moves: two fingers down and up is a gesture of its own (zoom out, in maps).
        if event.delta == 0.0 {
            return;
        }
        let Some((_, size)) = self.video_rect() else { return };
        let (start, min, max) = spreads(size);
        let (center, spread) = match self.pinch.as_ref().and_then(|p| p.trackpad) {
            Some(held) => held,
            None => {
                let Some(center) = self.to_phone(event.position) else { return };
                self.put_fingers(around(center, start), Some((center, start)));
                (center, start)
            }
        };
        let spread = spread * (1.0 + event.delta).clamp(0.5, 2.0);
        self.put_fingers(around(center, spread), Some((center, spread)));
        if !(min..=max).contains(&spread) {
            self.lift_fingers();
        }
    }

    /// Resizes an app's display to the view once the view has kept a new size for a moment (each
    /// resize makes the app relayout, so not on every frame of a window drag).
    fn follow_size(&mut self, window: &Window) {
        let Some(client) = self.client.as_ref().filter(|_| self.flex) else { return };
        let bounds = self.bounds.get();
        let scale = window.scale_factor();
        let wanted = (
            (f32::from(bounds.size.width) * scale).round() as u32 & !1,
            (f32::from(bounds.size.height) * scale).round() as u32 & !1,
        );
        if wanted.0 < 64 || wanted.1 < 64 || wanted == self.display_size {
            self.resize_since = None;
            return;
        }
        match self.resize_since {
            Some((size, since)) if size == wanted && since.elapsed() > Duration::from_millis(200) => {
                client.resize(wanted.0, wanted.1);
                self.display_size = wanted;
                self.resize_since = None;
            }
            Some((size, _)) if size == wanted => {}
            _ => self.resize_since = Some((wanted, Instant::now())),
        }
    }

    /// Where the video is drawn inside the view (it keeps its shape).
    fn video_rect(&self) -> Option<(Bounds<Pixels>, (u32, u32))> {
        let size = self.client.as_ref()?.size();
        if size.0 == 0 {
            return None;
        }
        let bounds = self.bounds.get();
        let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let scale = (bw / size.0 as f32).min(bh / size.1 as f32);
        let (w, h) = (size.0 as f32 * scale, size.1 as f32 * scale);
        let origin = Point::new(bounds.origin.x + px((bw - w) / 2.0), bounds.origin.y + px((bh - h) / 2.0));
        Some((Bounds::new(origin, gpui::size(px(w), px(h))), size))
    }

    fn to_phone(&self, position: Point<Pixels>) -> Option<(f32, f32)> {
        let (rect, size) = self.video_rect()?;
        let x = (f32::from(position.x) - f32::from(rect.origin.x)) / f32::from(rect.size.width) * size.0 as f32;
        let y = (f32::from(position.y) - f32::from(rect.origin.y)) / f32::from(rect.size.height) * size.1 as f32;
        Some((x, y))
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        // Ctrl-drag pinches (Option-drag on the Mac, where Ctrl-click is a right click).
        if event.modifiers.control || event.modifiers.alt {
            if let Some(fingers) = self.mirrored(event.position) {
                self.lift_fingers();
                self.put_fingers(fingers, None);
            }
            return;
        }
        if let (Some(client), Some((x, y))) = (&self.client, self.to_phone(event.position)) {
            self.pressed = true;
            client.touch(Touch::Down, x, y);
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        if self.pinch.as_ref().is_some_and(|p| p.trackpad.is_none()) {
            return self.lift_fingers();
        }
        self.release(event.position);
    }

    /// Ends the press under way, if there is one.
    fn release(&mut self, position: Point<Pixels>) {
        if !self.pressed {
            return;
        }
        self.pressed = false;
        if let (Some(client), Some((x, y)), Some((_, size))) = (&self.client, self.to_phone(position), self.video_rect()) {
            // Released outside: end the touch at the edge so Android doesn't keep it down.
            client.touch(Touch::Up, x.clamp(0.0, size.0 as f32 - 1.0), y.clamp(0.0, size.1 as f32 - 1.0));
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, _: &mut Context<Self>) {
        if let Some(pinch) = &self.pinch {
            if pinch.trackpad.is_none() {
                match self.mirrored(event.position) {
                    Some(fingers) if event.pressed_button == Some(MouseButton::Left) => self.put_fingers(fingers, None),
                    // Let go outside the view, which didn't hear of it.
                    _ => self.lift_fingers(),
                }
            }
            return;
        }
        if event.pressed_button.is_none() {
            self.release(event.position);
        }
        let (Some(client), Some((x, y))) = (&self.client, self.to_phone(event.position)) else { return };
        if self.pressed && event.pressed_button == Some(MouseButton::Left) {
            client.touch(Touch::Move, x, y);
        } else if event.pressed_button.is_none() {
            // Hovering over the phone's screen: tooltips, hover states and the mouse pointer.
            let size = self.client.as_ref().map(|c| c.size()).unwrap_or_default();
            if x >= 0.0 && y >= 0.0 && x < size.0 as f32 && y < size.1 as f32 {
                client.touch(Touch::Hover, x, y);
            }
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, _: &mut Context<Self>) {
        let (Some(client), Some((x, y))) = (&self.client, self.to_phone(event.position)) else { return };
        let (dx, dy) = match event.delta {
            ScrollDelta::Lines(lines) => (lines.x, lines.y),
            // Trackpads report pixels; about 40 make one wheel click.
            ScrollDelta::Pixels(pixels) => (f32::from(pixels.x) / 40.0, f32::from(pixels.y) / 40.0),
        };
        client.scroll(x, y, -dx, dy);
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(client) = &self.client else { return };
        let keystroke = &event.keystroke;
        if keystroke.modifiers.platform {
            return; // leave ⌘ shortcuts to the desktop
        }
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
            "home" => Some(122),
            "end" => Some(123),
            "pageup" => Some(92),
            "pagedown" => Some(93),
            _ => None,
        };
        if let Some(keycode) = keycode {
            client.key(keycode);
        } else if !keystroke.modifiers.control {
            if let Some(text) = &keystroke.key_char {
                client.text(text);
            }
        }
        cx.stop_propagation();
    }
}

impl Render for VideoView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bounds = self.bounds.clone();
        let content = match &self.shown {
            #[cfg(target_os = "macos")]
            Some(Shown::Gpu(buffer)) => gpui::surface(buffer.clone()).size_full().into_any_element(),
            Some(Shown::Image(image)) => img(image.clone()).size_full().object_fit(ObjectFit::Contain).into_any_element(),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(rgb(crate::ui::DIM))
                .child(self.status.clone())
                .into_any_element(),
        };
        div()
            .id("video")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .bg(rgb(0x000000))
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_scroll(cx.listener(Self::scroll))
            .on_pinch(cx.listener(Self::trackpad_pinch))
            .on_key_down(cx.listener(Self::key_down))
            // Right click is Back and middle click Home, as in scrcpy.
            .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, _| this.press(NavKey::Back)))
            .on_mouse_down(MouseButton::Middle, cx.listener(|this, _, _, _| this.press(NavKey::Home)))
            .child(canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {}).absolute().size_full())
            .child(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinch_fingers() {
        let center = (500.0, 1000.0);
        let [a, b] = around(center, 100.0);
        assert_eq!(((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0), center);
        let distance = ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
        assert!((distance - 200.0).abs() < 0.01);
        let (start, min, max) = spreads((1080, 2400));
        assert!(min < start && start < max && max * 2.0 <= 1080.0);
    }
}
