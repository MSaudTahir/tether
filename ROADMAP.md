# Roadmap

Where Tether is and where it's going. Update this file when something lands or plans change
(see [CONTRIBUTING.md](CONTRIBUTING.md)).

## Released

### 1.0.0

- macOS (SwiftUI, Liquid Glass), Linux (GTK4 + libadwaita) and Windows (WinUI 3) apps on one Rust
  core.
- Mirroring (one window per phone) and apps in their own resizable windows (virtual displays).
- Sections: Overview (status, controls, details, clipboard), Apps (with app actions),
  Notifications (cards; Tether Buddy runs their actions), Photos, Files.
- Setup wizard, scrcpy download and updates, USB and Wi-Fi (pairing, Go Wireless, reconnect).
- Releases built by GitHub Actions: `.dmg`, Windows installer and zip (x64, ARM64), Linux `.deb`,
  `.rpm` and `.tar.gz` (x86_64, ARM64).

## Unreleased

- A phone connected over both USB and Wi-Fi shows once (as Wi-Fi).
- Settings → adb shows adb's status and can restart its server (asking first when windows are
  open). macOS is built and run; Linux and Windows aren't built yet.
- Linux: a narrow window splits into sidebar and phone pages, and the Overview's buttons wrap.

## Known limitations

- Builds aren't signed: macOS needs right-click → Open the first time; Windows SmartScreen warns.
  Signing needs an Apple Developer ID and a Windows code-signing certificate.
- The macOS build is Apple Silicon only.
- Linux ARM64 packages aren't tested, and scrcpy has no prebuilt Linux ARM64 build (users install
  scrcpy 3.0+ themselves).
- Resizable app windows aren't Retina-sharp on macOS: scrcpy sizes a flex display's window in
  points there.
- Some phones (e.g. Xiaomi) don't let adb read the clipboard in the background, so "Copy Phone
  Clipboard" can't work on them.
- A notification's action can't open in an app window (it's started as the app that posted it,
  which can't use scrcpy's display), so notifications open in the mirror.
- The Windows download is ~70 MB: .NET and WinUI ship with the app. Trimming .NET breaks WinUI's
  interop.

## Next

Roughly in order:

1. **Unlock with Touch ID / Windows Hello**: keep the phone's PIN in the system keychain, protected
   by biometrics, and type it over adb to unlock the phone.
2. **Universal macOS build** (Intel and Apple Silicon).
3. **Tether's own mirror view**: implement scrcpy's client side (video decoding, input) in the core
   so the phone can show in native windows (rounded corners, glass/Mica) or inside the main window.
   A GPUI prototype is in [`gpui/`](gpui/): the core's scrcpy client decodes the video and sends
   input. On macOS it decodes with VideoToolbox and GPUI draws the decoder's GPU frames: the full
   1080×2400 at 54 fps for about 4% of a CPU core, against about 40% in software (OpenH264, still
   the fallback and the only decoder elsewhere). Hardware decoding on Windows (Media Foundation)
   and Linux (VA-API) is still to do.
4. **A full desktop experience**: Tether's GPUI client and scrcpy running the phone as a desktop.
   It is the Desktop mode of the GPUI Tether in [`gpui/`](gpui/). It is laid out like Android's desktop
   mode: desktop icons and a full-width taskbar with the launcher, apps, what's playing,
   notifications, the phone's status and the clock, which open a quick settings panel (media
   controls, toggles, brightness and volume) and a notification panel. Each app runs in a window
   of its own on its own virtual display, sized to the window, and any phone window can pop out
   into its own window on the computer and back without the app restarting. Windows remember
   where they were, snap to half the screen, and Alt-Tab switches them; mouse hover reaches the
   phone; APKs dropped on the desktop are installed; Preview shows images, PDFs and text; the
   phone's sound can play on the computer; panels and windows animate in.
   Notifications open in their app's window; with Tether
   Buddy they open the exact chat there and get their buttons, replies and clearing. It also has
   file explorers for the phone and the computer (drag files between them to copy) and a Settings
   app for the phone's network, display and sound settings. Tried on macOS. The app runs on Linux
   too, but this mode hasn't been checked there, and on Windows CI only builds it. Buddy 3's album art and seeking work on a phone;
   its notification buttons, replies and clearing haven't been tried yet. The
   last session's windows reopen (Settings ▸ Desktop turns that off), and a trackpad pinch or
   Ctrl-drag (Option-drag on the Mac) pinches with two fingers. The two-finger gesture was
   checked in Maps on a phone, the trackpad and drag themselves weren't. Next: more than two fingers.
5. **One Tether in GPUI**: replace the native apps (SwiftUI, WinUI, GTK) with the GPUI app in
   [`gpui/`](gpui/), so all three computers share one UI. On macOS it already does what the
   native app does (phones, pairing, setup, details, clipboard, notifications, apps, photos, files,
   settings), with the Desktop mode inside it, and replaces it locally. It runs on Linux (Fedora)
   too, and CI builds and tests it on Linux and Windows. Still to do: check every feature on Linux,
   run it on Windows, then switching the releases and CI over, installing Tether updates in the
   app (only once the releases have this app: until then an update would bring the native one back),
   and retiring the native apps. It has a first-run walkthrough like theirs. It downloads the scrcpy
   version its own client speaks (5.0.1), not the newest; the client still needs moving to scrcpy 5.2.

## Ideas

- Screen recording (scrcpy `--record`).
- The phone's camera as a webcam (scrcpy, Android 12+; a real webcam device on Linux).
- Gamepad passthrough (scrcpy `--gamepad`).
- Favorite or recent apps at the top of the grid.
- A menu bar / tray icon for quick Mirror and Screenshot.
- Finding phones on the network that have Wireless debugging on.
- Signed and notarized builds.
