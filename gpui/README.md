# GPUI mirror prototype

An experiment for [ROADMAP.md](../ROADMAP.md) items 3 and 4: Tether drawing the phone's screen
itself instead of opening scrcpy's window. The core's scrcpy client (`core/src/client.rs`, the
`client` feature) starts scrcpy's server on the phone, decodes its H.264 video with OpenH264 and
sends input back; this app draws the frames in a [GPUI](https://gpui.rs) window with rounded
corners and a toolbar.

It's not part of the Tether apps, releases or CI.

```bash
cd gpui
cargo run --release            # the first connected phone
cargo run --release -- SERIAL  # a specific one
```

`rust-toolchain.toml` pins a newer Rust than the rest of Tether (GPUI and the decoder's image
conversion need it); rustup installs it for this folder only. It uses the Tether app's data folder,
so the scrcpy Tether downloaded (its `scrcpy-server` must be scrcpy 5.0.1, the protocol the client
speaks) and the adb chosen in Settings.

## Controls

- Click and drag: touch. Scroll or two-finger swipe: scroll.
- Right click or Escape: Back. Middle click: Home. The toolbar has Back, Home and Recents.
- Typing goes to the focused field; arrows, Enter, Backspace, Tab and Delete are sent as keys.

## Limits (it's a prototype)

- Video only: no audio, clipboard, rotation handling beyond the new size, or multi-touch.
- Decoding is in software and each frame is uploaded as a new image, so the video is capped at
  1600 pixels on its longer side. A real version would decode in hardware (VideoToolbox, Media
  Foundation, VA-API) and hand the GPU a texture.
- Built and run on macOS only.
