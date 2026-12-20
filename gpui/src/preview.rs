//! Preview: the desktop's viewer for images, PDFs and text files, from either explorer. Arrow keys
//! go through the other files of the folder; zoom with ⌘+ and ⌘-, ⌘0 fits. Anything else (video,
//! audio) offers the computer's own app.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{canvas, div, img, prelude::*, px, rgb, Pixels, Size, Context, FocusHandle, KeyDownEvent, ObjectFit, RenderImage, SharedString, Window};
use smallvec::smallvec;

use crate::ui::{self, button, icon};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Image,
    Pdf,
    Text,
    Other,
}

pub fn kind(name: &str) -> Kind {
    let extension = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match extension.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "ico" | "svg" => Kind::Image,
        "pdf" => Kind::Pdf,
        "txt" | "md" | "log" | "json" | "csv" | "xml" | "html" | "htm" | "css" | "js" | "ts" | "rs" | "py" | "java" | "kt" | "c" | "h" | "cpp" | "swift" | "go"
        | "sh" | "yaml" | "yml" | "toml" | "ini" | "conf" | "cfg" | "properties" | "gradle" | "srt" => Kind::Text,
        _ => Kind::Other,
    }
}

/// Whether Preview shows `name` itself (rather than offering another app).
pub fn previews(name: &str) -> bool {
    kind(name) != Kind::Other
}

pub struct PreviewView {
    /// The folder's files Preview can step through, and which one is shown.
    files: Vec<PathBuf>,
    index: usize,
    /// 1 = fit the window.
    zoom: f32,
    text: Option<String>,
    pdf: Option<Pdf>,
    error: Option<String>,
    focus: FocusHandle,
    /// The picture area's size, from the last frame: zoomed pictures are this times the zoom.
    area: Rc<Cell<Option<Size<Pixels>>>>,
}

struct Pdf {
    pages: usize,
    page: usize,
    rendered: HashMap<usize, Arc<RenderImage>>,
    rendering: Option<usize>,
}

impl PreviewView {
    pub fn new(file: PathBuf, siblings: Vec<PathBuf>, cx: &mut Context<Self>) -> Self {
        let mut files: Vec<PathBuf> = siblings.into_iter().filter(|p| p.file_name().is_some_and(|n| previews(&n.to_string_lossy()))).collect();
        if !files.contains(&file) {
            files = vec![file.clone()];
        }
        let index = files.iter().position(|f| *f == file).unwrap_or(0);
        let mut view = PreviewView { files, index, zoom: 1.0, text: None, pdf: None, error: None, focus: cx.focus_handle(), area: Rc::new(Cell::new(None)) };
        view.load(cx);
        view
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    pub fn path(&self) -> &Path {
        &self.files[self.index]
    }

    pub fn name(&self) -> String {
        self.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.zoom = 1.0;
        self.text = None;
        self.pdf = None;
        self.error = None;
        let path = self.path().to_path_buf();
        match kind(&self.name()) {
            Kind::Text => match std::fs::read(&path) {
                Ok(mut bytes) => {
                    let cut = bytes.len() > 512 * 1024;
                    bytes.truncate(512 * 1024);
                    let mut text = String::from_utf8_lossy(&bytes).replace('\t', "    ");
                    if cut {
                        text.push_str("\n\n… (only the first 512 KB is shown)");
                    }
                    self.text = Some(text);
                }
                Err(e) => self.error = Some(e.to_string()),
            },
            Kind::Pdf => match pdf::pages(&path) {
                Some(pages) if pages > 0 => {
                    self.pdf = Some(Pdf { pages, page: 0, rendered: HashMap::new(), rendering: None });
                    self.render_page(cx);
                }
                _ => self.error = Some(if cfg!(target_os = "macos") { "Couldn't open this PDF".into() } else { "PDFs show here on macOS only for now".into() }),
            },
            _ => {}
        }
        cx.notify();
    }

    /// Draws the PDF's current page in the background, once.
    fn render_page(&mut self, cx: &mut Context<Self>) {
        let Some(pdf) = &mut self.pdf else { return };
        let page = pdf.page;
        if pdf.rendered.contains_key(&page) || pdf.rendering == Some(page) {
            return;
        }
        pdf.rendering = Some(page);
        let path = self.path().to_path_buf();
        cx.spawn(async move |this, cx| {
            let drawn = cx.background_executor().spawn(async move { pdf::render(&path, page, 1600) }).await;
            let _ = this.update(cx, |this, cx| {
                let Some(pdf) = &mut this.pdf else { return };
                pdf.rendering = None;
                match drawn.and_then(|(w, h, bgra)| image::RgbaImage::from_raw(w, h, bgra)) {
                    Some(buffer) => {
                        pdf.rendered.insert(page, Arc::new(RenderImage::new(smallvec![image::Frame::new(buffer)])));
                    }
                    None => this.error = Some("Couldn't draw this page".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.files.len() as isize;
        if count > 1 {
            self.index = (self.index as isize + by).rem_euclid(count) as usize;
            self.load(cx);
        }
    }

    fn turn(&mut self, by: isize, cx: &mut Context<Self>) {
        if let Some(pdf) = &mut self.pdf {
            pdf.page = (pdf.page as isize + by).clamp(0, pdf.pages as isize - 1) as usize;
            self.render_page(cx);
            cx.notify();
        }
    }

    fn zoom_by(&mut self, factor: f32, cx: &mut Context<Self>) {
        self.zoom = (self.zoom * factor).clamp(1.0, 8.0);
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.platform {
            match keystroke.key.as_str() {
                "=" | "+" => self.zoom_by(1.25, cx),
                "-" => self.zoom_by(0.8, cx),
                "0" => {
                    self.zoom = 1.0;
                    cx.notify();
                }
                _ => return,
            }
            cx.stop_propagation();
            return;
        }
        match keystroke.key.as_str() {
            "left" => self.step(-1, cx),
            "right" => self.step(1, cx),
            "up" | "pageup" => self.turn(-1, cx),
            "down" | "pagedown" | "space" => self.turn(1, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The image (or page): the whole of it fitted in the window, or zoomed in and scrollable.
    fn picture(&self, source: impl Into<gpui::ImageSource>) -> impl IntoElement {
        let area = self.area.clone();
        let measure = canvas(move |bounds, _, _| area.set(Some(bounds.size)), |_, _, _, _| {}).absolute().size_full();
        let picture = img(source).size_full().object_fit(ObjectFit::Contain);
        let fitted = self.zoom <= 1.0 || self.area.get().is_none();
        div().size_full().relative().bg(rgb(0x111114)).child(measure).child(if fitted {
            div().size_full().p_3().child(picture).into_any_element()
        } else {
            let size = self.area.get().unwrap_or_default();
            div()
                .id("picture")
                .absolute()
                .size_full()
                .overflow_scroll()
                .child(div().flex_none().w(size.width * self.zoom).h(size.height * self.zoom).p_3().child(picture))
                .into_any_element()
        })
    }
}

impl Render for PreviewView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.name();
        let path = self.path().to_path_buf();
        let kind = kind(&name);
        let body = if let Some(error) = &self.error {
            message("info", error, "").into_any_element()
        } else {
            match kind {
                Kind::Image => self.picture(path.clone()).into_any_element(),
                Kind::Pdf => match self.pdf.as_ref().and_then(|p| p.rendered.get(&p.page).cloned()) {
                    Some(page) => self.picture(page).into_any_element(),
                    None => message("doc", "Drawing the page…", "").into_any_element(),
                },
                Kind::Text => div()
                    .id("text")
                    .size_full()
                    .overflow_y_scroll()
                    .p_4()
                    .bg(rgb(0x141417))
                    .font_family("Menlo")
                    .text_sm()
                    .text_color(rgb(0xd8d8de))
                    .child(self.text.clone().unwrap_or_default())
                    .into_any_element(),
                Kind::Other => {
                    let size = std::fs::metadata(&path).map(|m| ui::bytes(m.len())).unwrap_or_default();
                    message(ui::file_icon(&name, false).0, "Preview can't show this file", &size).into_any_element()
                }
            }
        };
        let position = if self.files.len() > 1 { format!("{} of {}", self.index + 1, self.files.len()) } else { String::new() };
        let page = self.pdf.as_ref().map(|p| format!("Page {} of {}", p.page + 1, p.pages));
        let zoomable = matches!(kind, Kind::Image | Kind::Pdf) && self.error.is_none();
        let reveal = path.clone();
        div()
            .id("preview")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(ui::WINDOW))
            .text_color(rgb(ui::TEXT))
            .child(
                div()
                    .flex_none()
                    .h(px(48.0))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_1()
                    .border_b_1()
                    .border_color(rgb(ui::BORDER))
                    .child(ui::icon_button("prev-file", "arrow_back", self.files.len() > 1).on_click(cx.listener(|this, _, _, cx| this.step(-1, cx))))
                    .child(ui::icon_button("next-file", "arrow_forward", self.files.len() > 1).on_click(cx.listener(|this, _, _, cx| this.step(1, cx))))
                    .child(div().px_2().text_xs().text_color(rgb(ui::DIM)).child(position))
                    .child(div().flex_1())
                    .children(page.map(|page| {
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(ui::icon_button("page-up", "arrow_up", true).on_click(cx.listener(|this, _, _, cx| this.turn(-1, cx))))
                            .child(div().text_sm().child(page))
                            .child(ui::icon_button("page-down", "arrow_down", true).on_click(cx.listener(|this, _, _, cx| this.turn(1, cx))))
                    }))
                    .when(zoomable, |d| {
                        d.child(button("zoom-out", "−").on_click(cx.listener(|this, _, _, cx| this.zoom_by(0.8, cx))))
                            .child(div().w(px(48.0)).text_center().text_sm().child(format!("{:.0}%", self.zoom * 100.0)))
                            .child(button("zoom-in", "+").on_click(cx.listener(|this, _, _, cx| this.zoom_by(1.25, cx))))
                    })
                    .child(ui::icon_button("reveal", "folder_outline", true).on_click(move |_, _, cx| cx.reveal_path(&reveal)))
                    .child(button("open-with", "Open in app").child(icon("open", 15.0, 0xdae2f9)).on_click(move |_, _, cx| cx.open_with_system(&path))),
            )
            .child(div().flex_1().min_h_0().child(body))
    }
}

fn message(glyph: &str, title: &str, detail: &str) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .child(icon(glyph, 56.0, ui::DIM))
        .child(div().text_base().child(SharedString::from(title.to_string())))
        .child(div().text_sm().text_color(rgb(ui::DIM)).child(SharedString::from(detail.to_string())))
}

/// PDF pages drawn by CoreGraphics (macOS). Elsewhere there are none yet.
mod pdf {
    #[cfg(not(target_os = "macos"))]
    use std::path::Path;

    #[cfg(not(target_os = "macos"))]
    pub fn pages(_: &Path) -> Option<usize> {
        None
    }

    #[cfg(not(target_os = "macos"))]
    pub fn render(_: &Path, _: usize, _: u32) -> Option<(u32, u32, Vec<u8>)> {
        None
    }

    #[cfg(target_os = "macos")]
    pub use mac::{pages, render};

    #[cfg(target_os = "macos")]
    mod mac {
        use std::ffi::{c_void, CString};
        use std::os::unix::ffi::OsStrExt;
        use std::path::Path;

        type Ref = *mut c_void;

        #[repr(C)]
        #[derive(Clone, Copy)]
        struct CGRect {
            x: f64,
            y: f64,
            width: f64,
            height: f64,
        }

        #[repr(C)]
        #[derive(Clone, Copy)]
        struct CGAffineTransform {
            a: f64,
            b: f64,
            c: f64,
            d: f64,
            tx: f64,
            ty: f64,
        }

        const CROP_BOX: i32 = 1;
        /// kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little: BGRA in memory, as GPUI wants.
        const BGRA: u32 = 2 | (2 << 12);

        #[link(name = "CoreGraphics", kind = "framework")]
        unsafe extern "C" {
            fn CGDataProviderCreateWithFilename(filename: *const std::ffi::c_char) -> Ref;
            fn CGDataProviderRelease(provider: Ref);
            fn CGPDFDocumentCreateWithProvider(provider: Ref) -> Ref;
            fn CGPDFDocumentRelease(document: Ref);
            fn CGPDFDocumentGetNumberOfPages(document: Ref) -> usize;
            fn CGPDFDocumentGetPage(document: Ref, number: usize) -> Ref;
            fn CGPDFPageGetBoxRect(page: Ref, kind: i32) -> CGRect;
            fn CGPDFPageGetRotationAngle(page: Ref) -> i32;
            fn CGPDFPageGetDrawingTransform(page: Ref, kind: i32, rect: CGRect, rotate: i32, preserve_aspect: bool) -> CGAffineTransform;
            fn CGColorSpaceCreateDeviceRGB() -> Ref;
            fn CGColorSpaceRelease(space: Ref);
            fn CGBitmapContextCreate(data: *mut c_void, width: usize, height: usize, bits: usize, row: usize, space: Ref, info: u32) -> Ref;
            fn CGContextRelease(context: Ref);
            fn CGContextSetRGBFillColor(context: Ref, r: f64, g: f64, b: f64, a: f64);
            fn CGContextFillRect(context: Ref, rect: CGRect);
            fn CGContextConcatCTM(context: Ref, transform: CGAffineTransform);
            fn CGContextDrawPDFPage(context: Ref, page: Ref);
        }

        /// An open PDF, closed when dropped.
        struct Document(Ref);

        impl Document {
            fn open(path: &Path) -> Option<Document> {
                let name = CString::new(path.as_os_str().as_bytes()).ok()?;
                // SAFETY: plain CoreGraphics calls; every created object is released.
                unsafe {
                    let provider = CGDataProviderCreateWithFilename(name.as_ptr());
                    if provider.is_null() {
                        return None;
                    }
                    let document = CGPDFDocumentCreateWithProvider(provider);
                    CGDataProviderRelease(provider);
                    (!document.is_null()).then_some(Document(document))
                }
            }
        }

        impl Drop for Document {
            fn drop(&mut self) {
                // SAFETY: created by CGPDFDocumentCreateWithProvider and released once.
                unsafe { CGPDFDocumentRelease(self.0) }
            }
        }

        pub fn pages(path: &Path) -> Option<usize> {
            let document = Document::open(path)?;
            // SAFETY: a valid document.
            Some(unsafe { CGPDFDocumentGetNumberOfPages(document.0) })
        }

        /// Page `index` (from 0), `width` pixels wide: (width, height, BGRA pixels).
        pub fn render(path: &Path, index: usize, width: u32) -> Option<(u32, u32, Vec<u8>)> {
            let document = Document::open(path)?;
            // SAFETY: the page belongs to the document, which outlives it here; the bitmap
            // context draws into `pixels`, which outlives the context.
            unsafe {
                let page = CGPDFDocumentGetPage(document.0, index + 1);
                if page.is_null() {
                    return None;
                }
                let rect = CGPDFPageGetBoxRect(page, CROP_BOX);
                let turned = CGPDFPageGetRotationAngle(page).rem_euclid(180) == 90;
                let (page_w, page_h) = if turned { (rect.height, rect.width) } else { (rect.width, rect.height) };
                if page_w <= 0.0 || page_h <= 0.0 {
                    return None;
                }
                let height = ((width as f64) * page_h / page_w).round().max(1.0) as u32;
                let mut pixels = vec![0u8; width as usize * height as usize * 4];
                let space = CGColorSpaceCreateDeviceRGB();
                let context = CGBitmapContextCreate(pixels.as_mut_ptr().cast(), width as usize, height as usize, 8, width as usize * 4, space, BGRA);
                CGColorSpaceRelease(space);
                if context.is_null() {
                    return None;
                }
                let target = CGRect { x: 0.0, y: 0.0, width: width as f64, height: height as f64 };
                CGContextSetRGBFillColor(context, 1.0, 1.0, 1.0, 1.0);
                CGContextFillRect(context, target);
                // Fits the page (and its rotation) into the bitmap; the transform only scales
                // down, so scale the page box up first for a sharp page.
                let scale = width as f64 / page_w;
                CGContextConcatCTM(context, CGAffineTransform { a: scale, b: 0.0, c: 0.0, d: scale, tx: 0.0, ty: 0.0 });
                let unscaled = CGRect { x: 0.0, y: 0.0, width: page_w, height: page_h };
                CGContextConcatCTM(context, CGPDFPageGetDrawingTransform(page, CROP_BOX, unscaled, 0, true));
                CGContextDrawPDFPage(context, page);
                CGContextRelease(context);
                Some((width, height, pixels))
            }
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    /// Draws the first page of a PDF named by TETHER_TEST_PDF (skipped without one).
    #[test]
    fn draws_a_pdf_page() {
        let Some(path) = std::env::var_os("TETHER_TEST_PDF") else { return };
        let path = std::path::PathBuf::from(path);
        assert!(super::pdf::pages(&path).unwrap() > 0);
        let (w, h, pixels) = super::pdf::render(&path, 0, 400).unwrap();
        assert_eq!((w as usize * h as usize * 4), pixels.len());
        // Not all white: something was drawn.
        assert!(pixels.chunks(4).any(|p| p[0] < 200));
    }
}
