# Tether in GPUI

Tether rebuilt with [GPUI](https://gpui.rs), one UI for every computer (ROADMAP.md item 5). It
draws the phone itself instead of opening scrcpy's windows: the core's scrcpy client
(`core/src/client.rs`, the `client` feature) starts scrcpy's server on the phone, decodes its
H.264 video and sends input back. It includes the Desktop mode (ROADMAP.md item 4), where the
phone runs as an Android-style desktop.

Runs on macOS and Linux (Fedora). CI (`.github/workflows/gpui.yml`) builds and tests it on Linux (x64),
Windows (x64 and ARM64) and macOS and keeps the binaries as artifacts, but it hasn't been run on
Windows yet. The releases still ship the native apps. It prints warnings and errors to
the terminal; `RUST_LOG=info` (or `debug`) shows more.

```bash
cd gpui
cargo run --release            # picks the first connected phone
cargo run --release -- SERIAL  # picks a specific one
./bundle.sh                    # macOS: build/Tether.app, to drag into Applications
```

## Main window

- **Phones** in the sidebar, over USB or Wi-Fi, with what's in the way (allow USB debugging,
  offline). **Pair over Wi-Fi** pairs with a code and connects; **Tether settings** picks adb,
  restarts it and downloads scrcpy.
- **First run**: a short walkthrough gets scrcpy, picks an adb and helps connect a phone (Tether
  settings can show it again). Tether's client only speaks scrcpy 5.0.1, so that's the version it
  downloads, not the newest; if another one is in use it says so and offers the right one.
- Each phone's page: **Open Desktop** (the Desktop mode, below), **Mirror screen** (the phone in
  a window of its own), and **Go wireless** over USB. Tabs:
  - Overview: model, Android, battery, screen, storage and memory; send or copy the clipboard,
    open a copied link on the phone, screenshot to the Desktop, restart; notifications (clicking
    one opens it on the phone and shows the phone).
  - Apps: every app with its icon; double-click opens it in a window of its own. Pick one for App
    info, Force stop, Clear data and Uninstall (those two ask first).
  - Photos: recent photos; clicking one opens it in Preview.
  - Files: the phone's file explorer.
  - Settings: the phone's settings, as in the Desktop's Settings app.

## Desktop mode

`rust-toolchain.toml` pins a newer Rust than the rest of Tether (GPUI and the decoder's image
conversion need it); rustup installs it for this folder only. It uses the Tether app's data folder,
so the scrcpy Tether downloaded (its `scrcpy-server` must be scrcpy 5.0.1, the protocol the client
speaks) and the adb chosen in Settings. The desktop's own choices (pinned apps, wallpaper,
decoding) are saved there in `gpui-desktop.json`.

- **Desktop**, laid out like Android's desktop mode: icons for the phone's screen, Files, the
  computer's files, All apps, Settings and any pinned apps. Double-click opens; right-click
  removes a pinned app.
- **Taskbar**, full width along the bottom (there's no top bar): the launcher, the desktop's apps,
  pinned apps and running windows, with a dot under the ones running (clicking a running app
  brings it forward or minimises it). On the right: what's playing, with play/pause; where the
  phone's sound plays; the apps
  with notifications and how many; and the phone's Wi-Fi, Bluetooth, Do Not Disturb and battery,
  with the clock and date.
- **Quick settings** (click the clock): what's playing, with its art, previous/play/next and the
  position; tiles for Wi-Fi, Bluetooth, mobile data, airplane mode, Do Not Disturb, dark theme,
  location, auto-rotate, battery saver and stay awake; phone sound on this computer; brightness
  and media volume sliders.
- **Phone sound** (the speaker in the taskbar, or quick settings): plays the phone's sound on the
  computer instead of the phone (Android 11 or later), until it's turned off.
- **Notifications** (click the bell or the apps): a panel of cards, and new ones pop up briefly
  above the taskbar (not in Do Not Disturb). Clicking one opens its app in a window of its own;
  with Tether Buddy it runs the notification's own action on that window's display, so the exact
  chat opens there and not on the phone's screen. Buddy also adds the notification's buttons
  (Reply opens a text field: type, Enter sends), clearing one or all, and album art, the song's
  length and seeking. Without Buddy the panel offers to install it.
- **Launcher** (bottom left): every app on the phone, with search (just type) and + to pin an
  app. Panels, the launcher, notifications and windows move in when they open.
- **Windows**: the phone's screen, and each app in a window of its own on its own virtual
  display, sized to the window (resizing the window resizes the display). Captions have Back,
  Home and Recents, minimise, maximise (or double-click) and close; drag the caption to move,
  and the sides, bottom or bottom corners to resize. The phone's screen window keeps the phone's
  shape.
- **Window handling**: windows open where that kind of window was last. Drag a caption to the left
  or right edge to fill that half of the screen, or to the top to maximise. Alt-Tab (Shift to go
  back) switches windows. The windows open last time come back, one after another, where they were
  (Settings ▸ Desktop turns that off). Popped-out windows and previews don't.
- **Pop out**: the pop-out button in a phone window's caption moves it into a window of its own
  on the computer, and its laptop button puts it back on the desktop. The stream moves with it,
  so the app carries on where it was.
- **Hover**: moving the mouse over a phone window hovers on the phone, so tooltips, hover states
  and the mouse pointer work.
- **Install by dropping**: drop APK files on the desktop to install them on the phone.
- **Preview**: images, PDFs (macOS) and text files open in Preview from either explorer. Arrow
  keys step through the folder's files (Up and Down turn PDF pages); ⌘+, ⌘- and ⌘0 zoom. Other
  files open in the computer's own app.
- **Files**: two explorers, for the phone and for this computer. Browse, open (phone files open
  as a copy), make folders, rename, delete (the computer's deletes go to the Trash), show hidden
  files. Drag files from one explorer to the other to copy them, onto a folder or into the folder
  shown. Files dropped from Finder or Explorer go to the phone.
- **Settings**: Network (Wi-Fi, Bluetooth, mobile data, airplane mode, location); Display
  (brightness, adaptive brightness, dark theme, auto-rotate, text size, animation speed, screen
  timeout, stay awake, battery saver, show taps); Sound (media, ring, notification and alarm
  volumes, Do Not Disturb); Phone tools (a screenshot to the Desktop folder, the clipboard both
  ways, installing an APK, restarting the phone); Desktop (wallpaper, hardware decoding);
  Connection (adb, how the phone is connected, Tether Buddy); About phone; and About Tether
  (version, what it runs on, credits).
- **Hardware decoding** on macOS: VideoToolbox decodes, and GPUI draws the decoder's GPU frames
  without copying. If VideoToolbox can't, or Settings turns it off, OpenH264 decodes in software.

Icons are Tether's own vector glyphs (`src/icons.rs`).

## Controls

- In a phone window: click and drag to touch, scroll or two-finger swipe to scroll. Right click
  or Escape is Back, middle click is Home.
- Two fingers: pinch on the trackpad, or Ctrl-drag (Option-drag on the Mac), which mirrors a second
  finger through the middle of the screen, as in scrcpy.
- Typing goes to the focused field; arrows, Enter, Backspace, Tab and Delete are sent as keys.
- ⌘K all apps, ⌘E phone files, ⇧⌘E this computer's files, ⌘, Settings, ⌘W close, ⌘M minimise.

## Limits (it's a prototype)

- The quick settings, what's playing and notifications are read over adb every few seconds, so
  changes made on the phone show up after a moment. Some toggles (Wi-Fi, mobile data, airplane
  mode) may be refused by some phones' adb.
- Two fingers at most. Rotation is only handled as a new frame size. Phone sound plays raw (not
  compressed), which is fine over USB and good Wi-Fi.
- Hardware decoding is macOS only; Windows (Media Foundation) and Linux (VA-API) decode in software,
  where each frame is uploaded as a new image.
- Mostly tried on macOS. It runs on Fedora, but not every feature has been checked there. On Windows
  it builds and its tests pass in CI, but it hasn't been tried.
