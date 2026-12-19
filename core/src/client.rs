//! Tether's own scrcpy client (prototype, behind the `client` feature): starts scrcpy's server on
//! the phone, decodes its H.264 video into RGBA frames and sends input back, so a UI can draw the
//! phone itself instead of opening scrcpy's window.
//!
//! Matches the protocol of the scrcpy-server it's given (see scrcpy's doc/develop.md); the server
//! must be the same version as `SERVER_VERSION`.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use openh264::decoder::Decoder;
use openh264::formats::YUVSource;

use crate::adb::Adb;
use crate::util::command;
use crate::{CoreError, Result};

/// The scrcpy version whose server protocol this speaks.
pub const SERVER_VERSION: &str = "5.0.1";
const DEVICE_SERVER_PATH: &str = "/data/local/tmp/tether-scrcpy-server.jar";
const CODEC_H264: u32 = 0x6832_3634;

/// One decoded picture, RGBA, row after row.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// What the video thread reports.
pub enum Event {
    Frame(Frame),
    /// The stream ended, with the reason if it failed.
    Closed(Option<String>),
}

/// A button on Android's navigation bar, sent as a key press.
#[derive(Debug, Clone, Copy)]
pub enum NavKey {
    Back,
    Home,
    Recents,
    Power,
    VolumeUp,
    VolumeDown,
}

impl NavKey {
    fn keycode(self) -> i32 {
        match self {
            NavKey::Back => 4,
            NavKey::Home => 3,
            NavKey::Recents => 187,
            NavKey::Power => 26,
            NavKey::VolumeUp => 24,
            NavKey::VolumeDown => 25,
        }
    }
}

/// What a pointer did, in Android's MotionEvent terms.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Touch {
    Down,
    Up,
    Move,
}

/// A running connection to a phone: video comes in through `on_event`, input goes out through the
/// methods. Dropping it stops the server.
pub struct Client {
    server: Mutex<Child>,
    control: Mutex<TcpStream>,
    video: TcpStream,
    /// The size of the video, which positions in input events are relative to.
    size: Arc<Mutex<(u32, u32)>>,
    stopped: Arc<AtomicBool>,
}

impl Client {
    /// Pushes `server_path` (scrcpy-server) to the phone, starts it and connects. `max_size` caps
    /// the longer side of the video (0 = the phone's own size). Frames and the end of the stream are
    /// passed to `on_event` on a background thread.
    pub(crate) fn start(adb: Adb, serial: &str, server_path: &str, max_size: u32, on_event: impl Fn(Event) + Send + 'static) -> Result<Client> {
        adb.run(Some(serial), &["push", server_path, DEVICE_SERVER_PATH], Duration::from_secs(30))?;

        // A forward tunnel: the server listens on the phone and we connect through adb.
        let scid = random_scid();
        let socket = format!("localabstract:scrcpy_{scid:08x}");
        let port = free_port()?;
        adb.run(Some(serial), &["forward", &format!("tcp:{port}"), &socket], Duration::from_secs(10))?;

        let args = [
            "-s".to_string(),
            serial.to_string(),
            "shell".into(),
            format!("CLASSPATH={DEVICE_SERVER_PATH}"),
            "app_process".into(),
            "/".into(),
            "com.genymobile.scrcpy.Server".into(),
            SERVER_VERSION.into(),
            format!("scid={scid:08x}"),
            "log_level=info".into(),
            "tunnel_forward=true".into(),
            "audio=false".into(),
            "video_codec=h264".into(),
            format!("max_size={max_size}"),
            "stay_awake=true".into(),
            "cleanup=true".into(),
        ];
        let mut server = command(&adb.path).args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;

        // The server takes a moment to start listening; until then adb accepts and closes.
        let connected = connect(port, Duration::from_secs(10));
        // Once connected the tunnel isn't needed (like scrcpy, remove it now, so it can't be left
        // behind if the app exits without dropping the client).
        let _ = adb.run(Some(serial), &["forward", "--remove", &format!("tcp:{port}")], Duration::from_secs(5));
        let (mut video, control) = match connected {
            Ok(pair) => pair,
            Err(e) => {
                let _ = server.kill();
                return Err(e);
            }
        };

        // Device name (64 bytes, unused here), then the codec.
        let mut name = [0u8; 64];
        video.read_exact(&mut name)?;
        let codec = read_u32(&mut video)?;
        if codec != CODEC_H264 {
            return Err(CoreError::Failed(format!("Unexpected video codec {codec:#x}")));
        }

        let size = Arc::new(Mutex::new((0, 0)));
        let stopped = Arc::new(AtomicBool::new(false));
        {
            let (mut video, size, stopped) = (video.try_clone()?, size.clone(), stopped.clone());
            thread::spawn(move || {
                let result = read_video(&mut video, &size, &on_event);
                let error = if stopped.load(Ordering::Relaxed) { None } else { result.err().map(|e| e.to_string()) };
                on_event(Event::Closed(error));
            });
        }
        Ok(Client {
            server: Mutex::new(server),
            control: Mutex::new(control),
            video,
            size,
            stopped,
        })
    }

    /// A touch (one finger, as scrcpy's mouse) at `(x, y)` in video pixels.
    pub fn touch(&self, action: Touch, x: f32, y: f32) {
        let Some(position) = self.position(x, y) else { return };
        let (action, pressure, button) = match action {
            Touch::Down => (0u8, 0xffffu16, 1i32),
            Touch::Up => (1, 0, 1),
            Touch::Move => (2, 0xffff, 0),
        };
        let buttons: i32 = if action == 1 { 0 } else { 1 };
        let mut msg = vec![2u8, action];
        msg.extend_from_slice(&u64::MAX.to_be_bytes()); // the mouse pointer
        msg.extend_from_slice(&position);
        msg.extend_from_slice(&pressure.to_be_bytes());
        msg.extend_from_slice(&button.to_be_bytes());
        msg.extend_from_slice(&buttons.to_be_bytes());
        self.send(&msg);
    }

    /// Scrolls at `(x, y)`; `dx`/`dy` are in "clicks" of a mouse wheel (positive = right/up).
    pub fn scroll(&self, x: f32, y: f32, dx: f32, dy: f32) {
        let Some(position) = self.position(x, y) else { return };
        let mut msg = vec![3u8];
        msg.extend_from_slice(&position);
        msg.extend_from_slice(&scroll_fixed(dx).to_be_bytes());
        msg.extend_from_slice(&scroll_fixed(dy).to_be_bytes());
        msg.extend_from_slice(&0i32.to_be_bytes());
        self.send(&msg);
    }

    /// Presses and releases a navigation key.
    pub fn press(&self, key: NavKey) {
        self.key(key.keycode());
    }

    /// Presses and releases an Android key (a `KeyEvent.KEYCODE_*` value).
    pub fn key(&self, keycode: i32) {
        for action in [0u8, 1] {
            let mut msg = vec![0u8, action];
            msg.extend_from_slice(&keycode.to_be_bytes());
            msg.extend_from_slice(&0i32.to_be_bytes()); // repeat
            msg.extend_from_slice(&0i32.to_be_bytes()); // meta state
            self.send(&msg);
        }
    }

    /// Types text into the focused field.
    pub fn text(&self, text: &str) {
        let bytes = text.as_bytes();
        let mut msg = vec![1u8];
        msg.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        msg.extend_from_slice(bytes);
        self.send(&msg);
    }

    /// The video's current size (0×0 until the first frame).
    pub fn size(&self) -> (u32, u32) {
        *self.size.lock().unwrap()
    }

    fn position(&self, x: f32, y: f32) -> Option<Vec<u8>> {
        let (width, height) = self.size();
        if width == 0 || x < 0.0 || y < 0.0 || x >= width as f32 || y >= height as f32 {
            return None;
        }
        let mut out = Vec::with_capacity(12);
        out.extend_from_slice(&(x as i32).to_be_bytes());
        out.extend_from_slice(&(y as i32).to_be_bytes());
        out.extend_from_slice(&(width as u16).to_be_bytes());
        out.extend_from_slice(&(height as u16).to_be_bytes());
        Some(out)
    }

    fn send(&self, msg: &[u8]) {
        let _ = self.control.lock().unwrap().write_all(msg);
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        let _ = self.video.shutdown(Shutdown::Both);
        let _ = self.control.lock().unwrap().shutdown(Shutdown::Both);
        let _ = self.server.lock().unwrap().kill();
    }
}

/// Splits the video socket into packets and decodes them. Config packets (SPS/PPS) are kept and
/// sent to the decoder with the next frame, like scrcpy does.
fn read_video(video: &mut TcpStream, size: &Mutex<(u32, u32)>, on_event: &impl Fn(Event)) -> Result<()> {
    let mut decoder = Decoder::new().map_err(|e| CoreError::Failed(format!("H.264 decoder: {e}")))?;
    let mut config: Vec<u8> = Vec::new();
    let mut rgba = Vec::new();
    loop {
        let mut header = [0u8; 12];
        video.read_exact(&mut header)?;
        if header[0] & 0x80 != 0 {
            // A session packet: a new capture (e.g. the phone rotated) with its size.
            let width = u32::from_be_bytes(header[4..8].try_into().unwrap());
            let height = u32::from_be_bytes(header[8..12].try_into().unwrap());
            *size.lock().unwrap() = (width, height);
            continue;
        }
        let is_config = header[0] & 0x40 != 0;
        let length = u32::from_be_bytes(header[8..12].try_into().unwrap()) as usize;
        let mut packet = vec![0u8; length];
        video.read_exact(&mut packet)?;
        if is_config {
            config = packet;
            continue;
        }
        if !config.is_empty() {
            let mut merged = std::mem::take(&mut config);
            merged.extend_from_slice(&packet);
            packet = merged;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(Some(yuv)) => yuv,
            Ok(None) => continue,
            Err(e) => {
                // A broken packet shouldn't end the stream; the next key frame recovers.
                eprintln!("decode: {e}");
                continue;
            }
        };
        let (width, height) = decoded.dimensions();
        rgba.resize(width * height * 4, 0);
        decoded.write_rgba8(&mut rgba);
        on_event(Event::Frame(Frame { width: width as u32, height: height as u32, rgba: rgba.clone() }));
    }
}

/// Connects the video and control sockets. With a forward tunnel, adb accepts before the server
/// is listening; the server's dummy byte on the first socket says it's really there.
fn connect(port: u16, timeout: Duration) -> Result<(TcpStream, TcpStream)> {
    let start = Instant::now();
    loop {
        if let Ok(mut video) = TcpStream::connect(("127.0.0.1", port)) {
            let mut dummy = [0u8; 1];
            if video.read_exact(&mut dummy).is_ok() {
                let control = TcpStream::connect(("127.0.0.1", port))?;
                video.set_nodelay(true)?;
                control.set_nodelay(true)?;
                return Ok((video, control));
            }
        }
        if start.elapsed() > timeout {
            return Err(CoreError::Failed("scrcpy's server didn't start on the phone".into()));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn read_u32(stream: &mut impl Read) -> Result<u32> {
    let mut buf = [0u8; 4];
    stream.read_exact(&mut buf)?;
    Ok(u32::from_be_bytes(buf))
}

/// scrcpy sends scroll amounts as 16-bit fixed point over [-16, 16].
fn scroll_fixed(clicks: f32) -> i16 {
    let value = (clicks / 16.0).clamp(-1.0, 1.0);
    if value >= 1.0 { i16::MAX } else { (value * 32768.0) as i16 }
}

fn random_scid() -> u32 {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    (nanos ^ std::process::id().rotate_left(16)) & 0x7fff_ffff
}

fn free_port() -> Result<u16> {
    Ok(TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_encoding() {
        assert_eq!(scroll_fixed(16.0), i16::MAX);
        assert_eq!(scroll_fixed(-16.0), i16::MIN);
        assert_eq!(scroll_fixed(1.0), 2048);
        assert_eq!(scroll_fixed(0.0), 0);
    }
}
