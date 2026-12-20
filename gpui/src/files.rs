//! File explorers for the phone and for this computer. Both browse, open, make folders, rename and
//! delete (the computer's deletes go to the Trash). Dragging files from one to the other copies them
//! (onto a folder, or into the folder shown); files dropped from Finder or Explorer go to the phone.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, rgb, App, Context, EventEmitter, ExternalPaths, FocusHandle, KeyDownEvent, PathPromptOptions, Pixels,
    Point, SharedString, Window,
};
use tether_core::Core;

use crate::ui::{self, button, filled_button, icon, icon_button};

/// Asks the desktop to show a file in Preview (a local copy, for phone files), with the folder's
/// other files to step through.
pub struct PreviewFile {
    pub file: PathBuf,
    pub siblings: Vec<PathBuf>,
}

impl EventEmitter<PreviewFile> for FilesView {}

/// Which side a window shows.
#[derive(Clone, Copy, PartialEq)]
pub enum Side {
    Phone,
    Computer,
}

#[derive(Clone)]
struct Entry {
    name: String,
    path: String,
    folder: bool,
    size: u64,
    modified: i64,
}

/// Files being dragged between explorers.
#[derive(Clone)]
pub struct DraggedFiles {
    side: Side,
    paths: Vec<String>,
    label: String,
}

struct DragPreview(String);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px_3().py_1p5().rounded_full().bg(rgb(ui::ACCENT)).text_color(rgb(ui::ON_ACCENT)).text_sm().shadow_lg().flex().items_center().gap_2().child(ui::icon("file", 16.0, ui::ON_ACCENT)).child(self.0.clone())
    }
}

enum Edit {
    NewFolder(String),
    Rename { from: String, name: String },
}

pub struct FilesView {
    core: Arc<Core>,
    serial: String,
    side: Side,
    path: String,
    entries: Vec<Entry>,
    loading: bool,
    error: Option<String>,
    selected: Option<String>,
    back: Vec<String>,
    forward: Vec<String>,
    edit: Option<Edit>,
    confirm_delete: bool,
    hidden: bool,
    /// What's happening (copying, deleting) or what happened.
    status: Option<String>,
    busy: usize,
    focus: FocusHandle,
}

impl FilesView {
    pub fn new(core: Arc<Core>, serial: String, side: Side, cx: &mut Context<Self>) -> Self {
        let path = match side {
            Side::Phone => "/sdcard".to_string(),
            Side::Computer => home().to_string_lossy().into_owned(),
        };
        let mut view = FilesView {
            core,
            serial,
            side,
            path,
            entries: Vec::new(),
            loading: false,
            error: None,
            selected: None,
            back: Vec::new(),
            forward: Vec::new(),
            edit: None,
            confirm_delete: false,
            hidden: false,
            status: None,
            busy: 0,
            focus: cx.focus_handle(),
        };
        view.reload(cx);
        view
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    fn places(&self) -> Vec<(&'static str, String, String)> {
        match self.side {
            Side::Phone => [
                ("phone", "Internal storage", "/sdcard"),
                ("download", "Downloads", "/sdcard/Download"),
                ("camera", "Camera", "/sdcard/DCIM/Camera"),
                ("image", "Pictures", "/sdcard/Pictures"),
                ("doc", "Documents", "/sdcard/Documents"),
                ("audio", "Music", "/sdcard/Music"),
                ("video", "Movies", "/sdcard/Movies"),
            ]
            .into_iter()
            .map(|(i, n, p)| (i, n.to_string(), p.to_string()))
            .collect(),
            Side::Computer => {
                let home = home();
                let mut places = vec![("home", "Home".to_string(), home.to_string_lossy().into_owned())];
                for (icon, name) in [("monitor", "Desktop"), ("doc", "Documents"), ("download", "Downloads"), ("image", "Pictures"), ("audio", "Music"), ("video", "Movies")] {
                    let path = home.join(name);
                    if path.is_dir() {
                        places.push((icon, name.to_string(), path.to_string_lossy().into_owned()));
                    }
                }
                places.push(("storage", "Computer".to_string(), if cfg!(windows) { "C:\\".into() } else { "/".into() }));
                places
            }
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        let (core, serial, path, hidden, side) = (self.core.clone(), self.serial.clone(), self.path.clone(), self.hidden, self.side);
        cx.spawn(async move |this, cx| {
            let listed = {
                let path = path.clone();
                cx.background_executor().spawn(async move { list(&core, &serial, side, &path, hidden) }).await
            };
            let _ = this.update(cx, |this, cx| {
                if this.path != path {
                    return; // the user moved on
                }
                this.loading = false;
                match listed {
                    Ok(entries) => {
                        this.entries = entries;
                        this.error = None;
                    }
                    Err(e) => {
                        this.entries.clear();
                        this.error = Some(e);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn go(&mut self, path: String, cx: &mut Context<Self>) {
        if path == self.path {
            return;
        }
        self.back.push(std::mem::replace(&mut self.path, path));
        self.forward.clear();
        self.after_move(cx);
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.back.pop() {
            self.forward.push(std::mem::replace(&mut self.path, path));
            self.after_move(cx);
        }
    }

    fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.forward.pop() {
            self.back.push(std::mem::replace(&mut self.path, path));
            self.after_move(cx);
        }
    }

    fn go_up(&mut self, cx: &mut Context<Self>) {
        let parent = match self.side {
            Side::Phone => self.path.rsplit_once('/').map(|(p, _)| if p.is_empty() { "/".to_string() } else { p.to_string() }),
            Side::Computer => Path::new(&self.path).parent().map(|p| p.to_string_lossy().into_owned()),
        };
        if let Some(parent) = parent {
            self.go(parent, cx);
        }
    }

    fn after_move(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.edit = None;
        self.confirm_delete = false;
        self.entries.clear();
        self.reload(cx);
    }

    fn selected_entry(&self) -> Option<&Entry> {
        let selected = self.selected.as_ref()?;
        self.entries.iter().find(|f| &f.path == selected)
    }

    /// Runs a file operation off the UI, showing `doing` meanwhile, then the result, and reloads.
    fn run(&mut self, doing: String, work: impl FnOnce(&Core) -> Result<String, String> + Send + 'static, cx: &mut Context<Self>) {
        self.status = Some(doing);
        self.busy += 1;
        let core = self.core.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { work(&core) }).await;
            let _ = this.update(cx, |this, cx| {
                this.busy -= 1;
                this.status = Some(result.unwrap_or_else(|e| e));
                this.reload(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn open(&mut self, entry: Entry, cx: &mut Context<Self>) {
        if entry.folder {
            self.go(entry.path, cx);
            return;
        }
        let preview = crate::preview::previews(&entry.name);
        if self.side == Side::Computer {
            if preview {
                let siblings = self.entries.iter().filter(|e| !e.folder).map(|e| PathBuf::from(&e.path)).collect();
                cx.emit(PreviewFile { file: PathBuf::from(&entry.path), siblings });
            } else {
                cx.open_with_system(Path::new(&entry.path));
            }
            return;
        }
        // A phone file opens as a copy: in Preview, or with the computer's own app for it.
        let dir = std::env::temp_dir().join("Tether Files");
        let _ = std::fs::create_dir_all(&dir);
        let (core, serial) = (self.core.clone(), self.serial.clone());
        self.status = Some(format!("Opening {}…", entry.name));
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { core.download_file(serial, entry.path, dir.to_string_lossy().into()) }).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(local) => {
                        if preview {
                            cx.emit(PreviewFile { file: PathBuf::from(&local), siblings: Vec::new() });
                        } else {
                            cx.open_with_system(Path::new(&local));
                        }
                        this.status = None;
                    }
                    Err(e) => this.status = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Copies files from the other side into `folder` on this one.
    fn receive(&mut self, from: Side, paths: Vec<String>, folder: String, cx: &mut Context<Self>) {
        if from == self.side {
            return; // moving within one side isn't supported here
        }
        for path in paths {
            let name = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_string();
            let (serial, folder) = (self.serial.clone(), folder.clone());
            match self.side {
                Side::Phone => self.run(
                    format!("Copying {name} to the phone…"),
                    move |core| core.upload_file(serial, path, folder).map(|_| format!("Copied {name} to the phone")).map_err(|e| e.to_string()),
                    cx,
                ),
                Side::Computer => self.run(
                    format!("Copying {name} from the phone…"),
                    move |core| core.download_file(serial, path, folder).map(|local| format!("Copied to {local}")).map_err(|e| e.to_string()),
                    cx,
                ),
            }
        }
    }

    /// Files dropped from Finder/Explorer.
    fn receive_external(&mut self, paths: &ExternalPaths, folder: String, cx: &mut Context<Self>) {
        let paths: Vec<String> = paths.0.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        if self.side == Side::Phone {
            self.receive(Side::Computer, paths, folder, cx);
        } else {
            for path in paths {
                let target = Path::new(&folder).join(Path::new(&path).file_name().unwrap_or_default());
                self.run(format!("Copying {}…", target.display()), move |_| copy_local(Path::new(&path), &target).map(|_| "Copied".to_string()), cx);
            }
        }
    }

    fn pick_upload(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: true, multiple: true, prompt: Some("Copy to Phone".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |this, cx| {
                    let folder = this.path.clone();
                    let paths = paths.into_iter().map(|p| p.to_string_lossy().into_owned()).collect();
                    this.receive(Side::Computer, paths, folder, cx);
                });
            }
        })
        .detach();
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.selected_entry().cloned() else { return };
        let downloads = home().join("Downloads").to_string_lossy().into_owned();
        let serial = self.serial.clone();
        self.run(
            format!("Downloading {}…", entry.name),
            move |core| core.download_file(serial, entry.path, downloads).map(|local| format!("Downloaded to {local}")).map_err(|e| e.to_string()),
            cx,
        );
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        self.confirm_delete = false;
        let Some(entry) = self.selected_entry().cloned() else { return };
        self.selected = None;
        let (serial, side, name) = (self.serial.clone(), self.side, entry.name.clone());
        self.run(
            format!("Deleting {name}…"),
            move |core| match side {
                Side::Phone => core.delete_files(serial, vec![entry.path]).map(|_| format!("Deleted {name}")).map_err(|e| e.to_string()),
                Side::Computer => trash::delete(&entry.path).map(|_| format!("Moved {name} to the Trash")).map_err(|e| e.to_string()),
            },
            cx,
        );
    }

    fn finish_edit(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.edit.take() else { return };
        let (serial, side) = (self.serial.clone(), self.side);
        match edit {
            Edit::NewFolder(name) if valid_name(&name) => {
                let path = join(side, &self.path, &name);
                self.run(
                    format!("Making {name}…"),
                    move |core| match side {
                        Side::Phone => core.make_folder(serial, path).map_err(|e| e.to_string()),
                        Side::Computer => std::fs::create_dir(&path).map_err(|e| e.to_string()),
                    }
                    .map(|_| format!("Made {name}")),
                    cx,
                );
            }
            Edit::Rename { from, name } if valid_name(&name) => {
                let parent = match side {
                    Side::Phone => from.rsplit_once('/').map_or(String::new(), |(p, _)| p.to_string()),
                    Side::Computer => Path::new(&from).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
                };
                let to = join(side, &parent, &name);
                if to != from {
                    self.run(
                        format!("Renaming to {name}…"),
                        move |core| match side {
                            Side::Phone => core.rename_file(serial, from, to).map_err(|e| e.to_string()),
                            Side::Computer => std::fs::rename(&from, &to).map_err(|e| e.to_string()),
                        }
                        .map(|_| format!("Renamed to {name}")),
                        cx,
                    );
                }
            }
            _ => self.status = Some("Names can't be empty or contain / or \\".into()),
        }
        cx.notify();
    }

    fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.selected_entry().cloned() {
            self.edit = Some(Edit::Rename { from: entry.path, name: entry.name });
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let command = event.keystroke.modifiers.platform;
        if let Some(edit) = &mut self.edit {
            let text = match edit {
                Edit::NewFolder(text) | Edit::Rename { name: text, .. } => text,
            };
            match key {
                "enter" => self.finish_edit(cx),
                "escape" => self.edit = None,
                "backspace" => {
                    text.pop();
                }
                _ if !command && !event.keystroke.modifiers.control => {
                    if let Some(typed) = &event.keystroke.key_char {
                        text.push_str(typed);
                    }
                }
                _ => return,
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        match key {
            "backspace" if command => self.confirm_delete = self.selected.is_some(),
            "up" if command => self.go_up(cx),
            "down" if command => {
                if let Some(entry) = self.selected_entry().cloned() {
                    self.open(entry, cx);
                }
            }
            "enter" => self.start_rename(window, cx),
            "up" | "down" => {
                let index = self.selected.as_ref().and_then(|s| self.entries.iter().position(|f| &f.path == s));
                let next = match (key, index) {
                    (_, None) => 0,
                    ("up", Some(i)) => i.saturating_sub(1),
                    (_, Some(i)) => (i + 1).min(self.entries.len().saturating_sub(1)),
                };
                self.selected = self.entries.get(next).map(|f| f.path.clone());
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let has_selection = self.selected.is_some();
        let phone = self.side == Side::Phone;
        div()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_2()
            .border_b_1()
            .border_color(rgb(ui::BORDER))
            .child(icon_button("back", "arrow_back", !self.back.is_empty()).on_click(cx.listener(|this, _, _, cx| this.go_back(cx))))
            .child(icon_button("forward", "arrow_forward", !self.forward.is_empty()).on_click(cx.listener(|this, _, _, cx| this.go_forward(cx))))
            .child(icon_button("up", "arrow_up", self.path != "/").on_click(cx.listener(|this, _, _, cx| this.go_up(cx))))
            .child(icon_button("reload", "refresh", true).on_click(cx.listener(|this, _, _, cx| this.reload(cx))))
            .child(self.breadcrumbs(cx))
            .child(icon_button("new-folder", "new_folder", true).on_click(cx.listener(|this, _, window, cx| {
                this.edit = Some(Edit::NewFolder(String::new()));
                window.focus(&this.focus, cx);
                cx.notify();
            })))
            .when(phone, |d| {
                d.child(icon_button("upload", "upload", true).on_click(cx.listener(|this, _, _, cx| this.pick_upload(cx))))
                    .child(icon_button("download", "download", has_selection).on_click(cx.listener(|this, _, _, cx| this.download(cx))))
            })
            .child(icon_button("rename", "edit", has_selection).on_click(cx.listener(|this, _, window, cx| this.start_rename(window, cx))))
            .child(icon_button("delete", "delete", has_selection).on_click(cx.listener(|this, _, _, cx| {
                this.confirm_delete = this.selected.is_some();
                cx.notify();
            })))
            .child(icon_button("hidden", if self.hidden { "eye" } else { "eye_off" }, true).on_click(cx.listener(|this, _, _, cx| {
                this.hidden = !this.hidden;
                this.reload(cx);
            })))
    }

    fn breadcrumbs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut crumbs = div().flex_1().min_w_0().overflow_hidden().flex().items_center().gap_0p5().mx_2().text_sm();
        let separator = if self.side == Side::Computer && cfg!(windows) { '\\' } else { '/' };
        let parts: Vec<&str> = self.path.split(separator).filter(|p| !p.is_empty()).collect();
        let mut so_far = String::new();
        for (i, part) in parts.iter().enumerate() {
            if !(cfg!(windows) && self.side == Side::Computer && i == 0) {
                so_far.push(separator);
            }
            so_far.push_str(part);
            let target = so_far.clone();
            if i > 0 {
                crumbs = crumbs.child(div().text_color(rgb(ui::DIM)).child("›"));
            }
            let label = if self.side == Side::Phone && target == "/sdcard" { "Internal storage".to_string() } else { part.to_string() };
            let last = i + 1 == parts.len();
            crumbs = crumbs.child(
                div()
                    .id(SharedString::from(format!("crumb-{i}")))
                    .px_1()
                    .rounded_sm()
                    .when(last, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                    .when(!last, |d| d.cursor_pointer().hover(|s| s.bg(rgb(ui::ROW_HOVER))))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.go(target.clone(), cx))),
            );
        }
        crumbs
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let title = if self.side == Side::Phone { "Phone" } else { "This Computer" };
        let mut side = div().w(px(170.0)).flex_none().flex().flex_col().gap_0p5().p_2().border_r_1().border_color(rgb(ui::BORDER));
        side = side.child(div().px_2().pb_1().text_xs().text_color(rgb(ui::DIM)).child(title));
        for (i, (glyph, name, path)) in self.places().into_iter().enumerate() {
            let here = self.path == path;
            let target = path.clone();
            side = side.child(
                div()
                    .id(("place", i))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_2()
                    .rounded_full()
                    .text_sm()
                    .cursor_pointer()
                    .when(here, |d| d.bg(rgb(ui::SELECTED)))
                    .when(!here, |d| d.hover(|s| s.bg(rgb(ui::ROW_HOVER))))
                    .drag_over::<DraggedFiles>(|s, _, _, _| s.bg(rgb(0x1f3350)))
                    .on_drop(cx.listener(move |this, dragged: &DraggedFiles, _, cx| this.receive(dragged.side, dragged.paths.clone(), target.clone(), cx)))
                    .child(icon(glyph, 18.0, if here { ui::ACCENT } else { ui::DIM }))
                    .child(name)
                    .on_click(cx.listener(move |this, _, _, cx| this.go(path.clone(), cx))),
            );
        }
        side
    }

    fn row(&self, index: usize, entry: &Entry, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.selected.as_deref() == Some(entry.path.as_str());
        let renaming = match &self.edit {
            Some(Edit::Rename { from, name }) if *from == entry.path => Some(name.clone()),
            _ => None,
        };
        let name = match renaming {
            Some(text) => editing_field(text).into_any_element(),
            None => div().flex_1().min_w_0().truncate().child(entry.name.clone()).into_any_element(),
        };
        let open_entry = entry.clone();
        let path = entry.path.clone();
        let dragged = DraggedFiles { side: self.side, paths: vec![entry.path.clone()], label: entry.name.clone() };
        let folder = entry.folder.then(|| entry.path.clone());
        div()
            .id(("file", index))
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1p5()
            .rounded_lg()
            .text_sm()
            .when(selected, |d| d.bg(rgb(ui::SELECTED)))
            .when(!selected, |d| d.hover(|s| s.bg(rgb(ui::ROW_HOVER))))
            .child({
                let (glyph, color) = ui::file_icon(&entry.name, entry.folder);
                icon(glyph, 20.0, color)
            })
            .child(div().flex_1().min_w_0().flex().child(name))
            .child(div().w(px(90.0)).text_right().text_color(rgb(ui::DIM)).child(if entry.folder { String::new() } else { ui::bytes(entry.size) }))
            .child(div().w(px(150.0)).pl_3().text_color(rgb(ui::DIM)).truncate().child(ui::date(entry.modified)))
            .on_drag(dragged, |dragged: &DraggedFiles, _: Point<Pixels>, _: &mut Window, cx: &mut App| cx.new(|_| DragPreview(dragged.label.clone())))
            // Folders take drops from the other side.
            .when_some(folder, |d, folder| {
                d.drag_over::<DraggedFiles>(|s, _, _, _| s.bg(rgb(0x1f3350)))
                    .on_drop(cx.listener(move |this, dragged: &DraggedFiles, _, cx| this.receive(dragged.side, dragged.paths.clone(), folder.clone(), cx)))
            })
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.confirm_delete = false;
                if event.click_count() >= 2 {
                    this.open(open_entry.clone(), cx);
                } else {
                    this.selected = Some(path.clone());
                    cx.notify();
                }
            }))
    }
}

impl Render for FilesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().id("files").size_full().overflow_y_scroll().p_1().flex().flex_col();
        if let Some(Edit::NewFolder(text)) = &self.edit {
            list = list.child(div().flex().items_center().gap_2().px_3().py_1().rounded_md().bg(rgb(ui::SELECTED)).text_sm().child(icon("folder", 20.0, ui::ACCENT)).child(editing_field(text.clone())));
        }
        let rows: Vec<_> = self.entries.iter().enumerate().map(|(i, f)| self.row(i, f, cx).into_any_element()).collect();
        list = list.children(rows);
        if self.entries.is_empty() && self.edit.is_none() {
            let message = if self.loading {
                "Loading…".to_string()
            } else if let Some(error) = &self.error {
                format!("Can't open this folder: {error}")
            } else {
                "This folder is empty.".to_string()
            };
            list = list.child(div().p_6().text_sm().text_color(rgb(ui::DIM)).child(message));
        }
        let here = self.path.clone();
        let here_external = self.path.clone();
        let other = if self.side == Side::Phone { "this computer" } else { "the phone" };
        let footer = {
            let count = format!("{} item{} · drag files to or from {other} to copy them", self.entries.len(), if self.entries.len() == 1 { "" } else { "s" });
            let status = self.status.clone().unwrap_or(count);
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .border_t_1()
                .border_color(rgb(ui::BORDER))
                .text_xs()
                .text_color(rgb(ui::DIM))
                .when(self.busy > 0, |d| d.child(icon("refresh", 14.0, ui::ACCENT)))
                .child(div().flex_1().truncate().child(status))
        };
        let confirm = self.confirm_delete.then(|| {
            let name = self.selected_entry().map(|f| f.name.clone()).unwrap_or_default();
            let message = match self.side {
                Side::Phone => format!("Delete “{name}” from the phone? This can't be undone."),
                Side::Computer => format!("Move “{name}” to the Trash?"),
            };
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .bg(rgb(0x5c1a16))
                .text_sm()
                .child(div().flex_1().child(message))
                .child(button("cancel-delete", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                    this.confirm_delete = false;
                    cx.notify();
                })))
                .child(filled_button("confirm-delete", "Delete", true).on_click(cx.listener(|this, _, _, cx| this.delete(cx))))
        });

        div()
            .id("files-view")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(ui::WINDOW))
            .text_color(rgb(ui::TEXT))
            .child(self.toolbar(cx))
            .children(confirm)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.sidebar(cx))
                    .child(
                        div()
                            .id("drop-area")
                            .flex_1()
                            .min_w_0()
                            .drag_over::<DraggedFiles>(|s, _, _, _| s.bg(rgb(0x1a2a40)))
                            .drag_over::<ExternalPaths>(|s, _, _, _| s.bg(rgb(0x1a2a40)))
                            .on_drop(cx.listener(move |this, dragged: &DraggedFiles, _, cx| this.receive(dragged.side, dragged.paths.clone(), here.clone(), cx)))
                            .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| this.receive_external(paths, here_external.clone(), cx)))
                            .child(list),
                    ),
            )
            .child(footer)
    }
}

fn list(core: &Core, serial: &str, side: Side, path: &str, hidden: bool) -> Result<Vec<Entry>, String> {
    match side {
        Side::Phone => core
            .list_files(serial.to_string(), path.to_string(), hidden)
            .map(|files| files.into_iter().map(|f| Entry { name: f.name, path: f.path, folder: f.folder, size: f.size, modified: f.modified }).collect())
            .map_err(|e| e.to_string()),
        Side::Computer => {
            let mut entries = Vec::new();
            for item in std::fs::read_dir(path).map_err(|e| e.to_string())?.flatten() {
                let name = item.file_name().to_string_lossy().into_owned();
                if !hidden && name.starts_with('.') {
                    continue;
                }
                // Follows links, so a link to a folder opens like one.
                let Ok(meta) = std::fs::metadata(item.path()) else { continue };
                let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
                entries.push(Entry { name, path: item.path().to_string_lossy().into_owned(), folder: meta.is_dir(), size: meta.len(), modified });
            }
            entries.sort_by(|a, b| b.folder.cmp(&a.folder).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
            Ok(entries)
        }
    }
}

/// Copies a file or folder on this computer, without replacing anything already there.
fn copy_local(from: &Path, to: &Path) -> Result<(), String> {
    if to.exists() {
        return Err(format!("{} already exists", to.display()));
    }
    if from.is_dir() {
        std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
        for item in std::fs::read_dir(from).map_err(|e| e.to_string())?.flatten() {
            copy_local(&item.path(), &to.join(item.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(from, to).map(|_| ()).map_err(|e| e.to_string())
    }
}

fn editing_field(text: String) -> impl IntoElement {
    div().flex_1().px_1().rounded_sm().border_1().border_color(rgb(ui::ACCENT)).bg(rgb(0x18181c)).child(format!("{text}▏"))
}

fn valid_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty() && !name.contains(['/', '\\']) && name != "." && name != ".."
}

fn join(side: Side, folder: &str, name: &str) -> String {
    match side {
        Side::Phone => format!("{}/{}", folder.trim_end_matches('/'), name.trim()),
        Side::Computer => Path::new(folder).join(name.trim()).to_string_lossy().into_owned(),
    }
}

pub fn home() -> PathBuf {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_default()
}
