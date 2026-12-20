//! The desktop's look: Material-style dark colours, pill buttons and vector icons.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{canvas, div, prelude::*, px, relative, rgb, rgba, svg, App, Bounds, Div, MouseButton, Pixels, Rgba, SharedString, Stateful, Svg, Window};

use gpui::AnimationExt;

use crate::icons;

// Material 3 dark tones.
pub const TEXT: u32 = 0xe3e2e6;
pub const DIM: u32 = 0xa9abb4;
pub const ACCENT: u32 = 0xa8c7fa;
pub const ON_ACCENT: u32 = 0x062e6f;
pub const DANGER: u32 = 0xffb4ab;
pub const ON_DANGER: u32 = 0x690005;
pub const WINDOW: u32 = 0x1b1b1f;
pub const TITLE: u32 = 0x26272b;
pub const PANEL: u32 = 0x2a2b30;
pub const ROW_HOVER: u32 = 0x2f3036;
pub const SELECTED: u32 = 0x284777;
pub const TONAL: u32 = 0x3e4759;
pub const BORDER: u32 = 0x3a3b42;

pub fn glass() -> Rgba {
    rgba(0x1b1b1fe8)
}

/// A named icon (see icons.rs), tinted.
pub fn icon(name: &str, size: f32, color: u32) -> Svg {
    svg().path(icons::path(name)).size(px(size)).flex_none().text_color(rgb(color))
}

/// A tonal pill button with a label.
pub fn button(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    let id: SharedString = id.into();
    div()
        .id(id)
        .px_4()
        .py_1p5()
        .rounded_full()
        .bg(rgb(TONAL))
        .text_color(rgb(0xdae2f9))
        .hover(|s| s.bg(rgb(0x4a5468)))
        .active(|s| s.bg(rgb(0x566076)))
        .cursor_pointer()
        .text_sm()
        .font_weight(gpui::FontWeight::MEDIUM)
        .flex()
        .items_center()
        .justify_center()
        .gap_2()
        .child(label.into())
}

/// A filled pill button, for the main action.
pub fn filled_button(id: impl Into<SharedString>, label: impl Into<SharedString>, danger: bool) -> Stateful<Div> {
    let (bg, fg) = if danger { (DANGER, ON_DANGER) } else { (ACCENT, ON_ACCENT) };
    button(id, label).bg(rgb(bg)).text_color(rgb(fg)).hover(|s| s.opacity(0.9))
}

/// A round icon button, for toolbars.
pub fn icon_button(id: impl Into<SharedString>, name: &str, enabled: bool) -> Stateful<Div> {
    let id: SharedString = id.into();
    let base = div().id(id).size(px(34.0)).flex_none().rounded_full().flex().items_center().justify_center().child(icon(name, 20.0, TEXT));
    if enabled {
        base.cursor_pointer().hover(|s| s.bg(rgba(0xffffff14))).active(|s| s.bg(rgba(0xffffff26)))
    } else {
        base.opacity(0.35)
    }
}

/// An app-style icon: a glyph on a coloured circle, like a launcher icon.
pub fn app_icon(name: &str, size: f32, background: u32, foreground: u32) -> Div {
    div().size(px(size)).flex_none().rounded_full().bg(rgb(background)).flex().items_center().justify_center().child(icon(name, size * 0.52, foreground))
}

/// A switch, on or off.
pub fn switch(on: bool) -> Div {
    let (track, thumb) = if on { (ACCENT, ON_ACCENT) } else { (0x45464f, 0x8f9099) };
    div()
        .w(px(46.0))
        .h(px(28.0))
        .flex_none()
        .rounded_full()
        .bg(rgb(track))
        .when(!on, |d| d.border_2().border_color(rgb(0x8f9099)))
        .flex()
        .items_center()
        .px(px(4.0))
        .when(on, |d| d.justify_end())
        .child(div().size(px(if on { 20.0 } else { 14.0 })).rounded_full().bg(rgb(thumb)))
}

/// What a slider drag carries: which slider is being dragged.
#[derive(Clone)]
pub struct SliderDrag(SharedString);

struct NoPreview;

impl Render for NoPreview {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
    }
}

/// A slider from 0 to 1. `on_change` gets the new value on click and, if `drag`, while dragging.
pub fn slider(id: impl Into<SharedString>, value: f32, drag: bool, on_change: impl Fn(f32, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    let id: SharedString = id.into();
    let value = value.clamp(0.0, 1.0);
    let bounds: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::new(Cell::new(None));
    let on_change = Rc::new(on_change);
    let at = |bounds: Bounds<Pixels>, x: Pixels| ((x - bounds.left()) / bounds.size.width).clamp(0.0, 1.0);
    let element = div()
        .id(id.clone())
        .h(px(24.0))
        .flex_1()
        .min_w(px(60.0))
        .relative()
        .flex()
        .items_center()
        .cursor_pointer()
        .child({
            let bounds = bounds.clone();
            canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {}).absolute().size_full()
        })
        .child(div().h(px(6.0)).w_full().rounded_full().bg(rgb(0x45464f)).child(div().h_full().rounded_full().bg(rgb(ACCENT)).w(relative(value))))
        .child(div().absolute().left(relative(value)).ml(px(-8.0)).size(px(16.0)).rounded_full().bg(rgb(ACCENT)).border_2().border_color(rgb(WINDOW)))
        .on_mouse_down(MouseButton::Left, {
            let on_change = on_change.clone();
            move |event, window, cx| {
                cx.stop_propagation();
                if let Some(b) = bounds.get() {
                    on_change(at(b, event.position.x), window, cx);
                }
            }
        });
    if !drag {
        return element;
    }
    element.on_drag(SliderDrag(id.clone()), |_, _, _, cx| cx.new(|_| NoPreview)).on_drag_move::<SliderDrag>(move |event, window, cx| {
        if event.drag(cx).0 == id {
            on_change(at(event.bounds, event.event.position.x), window, cx);
        }
    })
}

/// A row of choices, one picked.
pub fn choices<T: Copy + PartialEq + 'static>(id: &str, options: &[(&'static str, T)], current: Option<T>, on_pick: impl Fn(T, &mut Window, &mut App) + 'static) -> Div {
    let on_pick = Rc::new(on_pick);
    let mut row = div().flex().flex_wrap().gap_1p5();
    for (i, (label, option)) in options.iter().copied().enumerate() {
        let picked = current == Some(option);
        let on_pick = on_pick.clone();
        row = row.child(
            div()
                .id(SharedString::from(format!("{id}-{i}")))
                .px_3()
                .py_1()
                .rounded_full()
                .text_sm()
                .cursor_pointer()
                .border_1()
                .border_color(rgb(if picked { SELECTED } else { 0x5b5c64 }))
                .when(picked, |d| d.bg(rgb(SELECTED)).text_color(rgb(0xd6e3ff)))
                .when(!picked, |d| d.hover(|s| s.bg(rgb(ROW_HOVER))))
                .child(label)
                .on_click(move |_, window, cx| on_pick(option, window, cx)),
        );
    }
    row
}

/// A file's icon and its colour, by its extension.
pub fn file_icon(name: &str, folder: bool) -> (&'static str, u32) {
    if folder {
        return ("folder", 0xa8c7fa);
    }
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "bmp" | "svg" => ("image", 0x8bd88f),
        "mp4" | "mkv" | "webm" | "3gp" | "mov" | "avi" => ("video", 0xf0a0c8),
        "mp3" | "m4a" | "aac" | "ogg" | "opus" | "flac" | "wav" => ("audio", 0xf5b971),
        "apk" | "apks" | "xapk" => ("android", 0x9fd67a),
        "zip" | "rar" | "7z" | "tar" | "gz" => ("archive", 0xd5bf8f),
        "pdf" | "doc" | "docx" | "odt" | "txt" | "md" | "log" | "json" | "xml" | "csv" | "xls" | "xlsx" | "ods" | "ppt" | "pptx" => ("doc", 0x9ecaff),
        _ => ("file", DIM),
    }
}

pub fn bytes(count: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = count as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{count} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// A Unix time as local date and time, e.g. "12 Dec 2026, 14:05".
pub fn date(seconds: i64) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_opt(seconds, 0) {
        chrono::LocalResult::Single(time) => time.format("%-d %b %Y, %H:%M").to_string(),
        _ => String::new(),
    }
}

/// `child` (positioned within the whole window) rising into place and fading in when it appears:
/// panels, the launcher, toasts.
pub fn rise(id: impl Into<gpui::ElementId>, child: impl IntoElement, distance: f32) -> impl IntoElement {
    div().absolute().inset_0().child(child).with_animation(
        id,
        gpui::Animation::new(std::time::Duration::from_millis(220)).with_easing(gpui::ease_out_quint()),
        move |d, t| {
            let offset = px((1.0 - t) * distance);
            d.top(offset).bottom(-offset).opacity(t)
        },
    )
}
