//! Tether's own scrcpy client (prototype, behind the `client` feature): starts scrcpy's server on
//! the phone, decodes its H.264 video and sends input back, so a UI can draw the phone itself
//! instead of opening scrcpy's window. It can show the phone's screen, or run an app on its own
//! virtual display (one per window, resizable).
//!
//! On macOS, video is decoded in hardware (VideoToolbox) into GPU buffers; elsewhere, or if
//! VideoToolbox can't, in software (OpenH264) into RGBA.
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

use openh264::formats::YUVSource;

use crate::adb::Adb;
use crate::util::command;
use crate::{CoreError, Result};

/// The scrcpy version whose server protocol this speaks.
pub const SERVER_VERSION: &str = "5.0.1";
/// Where a connection's copy of the server goes on the phone. One each: the server deletes its file
/// once it's running, which would take a shared one from under another that's just starting.
fn device_server_path(scid: u32) -> String {
    format!("/data/local/tmp/tether-scrcpy-server-{scid:08x}.jar")
}
const CODEC_H264: u32 = 0x6832_3634;

/// One decoded picture, RGBA, row after row.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// A decoded picture: on the GPU (macOS, hardware decoding) or in memory.
pub enum Picture {
    #[cfg(target_os = "macos")]
    Gpu(crate::videotoolbox::PixelBuffer),
    Rgba(Frame),
}

/// What the video thread reports.
pub enum Event {
    Frame(Picture),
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
    /// The pointer moved with no button down (hover: tooltips and hover states on the phone).
    Hover,
}

/// What a client shows.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Caps the longer side of the video (0 = full size). Ignored for virtual displays.
    pub max_size: u32,
    /// A new virtual display of this size and density instead of the phone's screen, e.g. for an
    /// app window. `None` mirrors the phone.
    pub display: Option<(u32, u32, u32)>,
    /// The app to start on the virtual display.
    pub app: Option<String>,
    /// Decode in software even where hardware decoding is available.
    pub software: bool,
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
    /// The virtual display's id on the phone, once the server has said it (app windows only).
    display_id: Arc<Mutex<Option<u32>>>,
}

impl Client {
    /// Pushes `server_path` (scrcpy-server) to the phone, starts it and connects. `max_size` caps
    /// the longer side of the video (0 = the phone's own size). Frames and the end of the stream are
    /// passed to `on_event` on a background thread.
    pub(crate) fn start(adb: Adb, serial: &str, server_path: &str, options: &Options, on_event: impl Fn(Event) + Send + 'static) -> Result<Client> {
        let scid = random_scid();
        let device_server = device_server_path(scid);
        adb.run(Some(serial), &["push", server_path, &device_server], Duration::from_secs(30))?;

        // A forward tunnel: the server listens on the phone and we connect through adb.
        let socket = format!("localabstract:scrcpy_{scid:08x}");
        let port = free_port()?;
        adb.run(Some(serial), &["forward", &format!("tcp:{port}"), &socket], Duration::from_secs(10))?;

        let mut args = vec![
            "-s".to_string(),
            serial.to_string(),
            "shell".into(),
            format!("CLASSPATH={device_server}"),
            "app_process".into(),
            "/".into(),
            "com.genymobile.scrcpy.Server".into(),
            SERVER_VERSION.into(),
            format!("scid={scid:08x}"),
            "log_level=info".into(),
            "tunnel_forward=true".into(),
            "audio=false".into(),
            "video_codec=h264".into(),
            "stay_awake=true".into(),
            "cleanup=true".into(),
        ];
        match options.display {
            // A flex display follows the window's size (see `resize`); closing it closes its apps.
            Some((width, height, dpi)) => args.extend([
                format!("new_display={width}x{height}/{dpi}"),
                "flex_display=true".into(),
                "vd_destroy_content=true".into(),
            ]),
            None => args.push(format!("max_size={}", options.max_size)),
        }
        let mut server = command(&adb.path).args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        // The server logs the virtual display it made ("New display: WxH/DPI (id=N)").
        let display_id = Arc::new(Mutex::new(None));
        if let Some(out) = server.stdout.take() {
            let display_id = display_id.clone();
            thread::spawn(move || {
                use std::io::BufRead;
                for line in std::io::BufReader::new(out).lines().map_while(std::result::Result::ok) {
                    if let Some(id) = parse_display_id(&line) {
                        *display_id.lock().unwrap() = Some(id);
                    }
                }
            });
        }

        // The server takes a moment to start listening; until then adb accepts and closes.
        let connected = connect(port, Duration::from_secs(10));
        // Once connected the tunnel isn't needed (like scrcpy, remove it now, so it can't be left
        // behind if the app exits without dropping the client).
        let _ = adb.run(Some(serial), &["forward", "--remove", &format!("tcp:{port}")], Duration::from_secs(5));
        let (mut video, control) = match connected {
            Ok(pair) => pair,
            Err(e) => {
                let _ = server.kill();
                // It may not have got as far as deleting its file.
                let _ = adb.run(Some(serial), &["shell", "rm", "-f", &device_server], Duration::from_secs(5));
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
            let (mut video, size, stopped, software) = (video.try_clone()?, size.clone(), stopped.clone(), options.software);
            thread::spawn(move || {
                let result = read_video(&mut video, &size, software, &on_event);
                let error = if stopped.load(Ordering::Relaxed) { None } else { result.err().map(|e| e.to_string()) };
                on_event(Event::Closed(error));
            });
        }
        let client = Client { server: Mutex::new(server), control: Mutex::new(control), video, size, stopped, display_id };
        if let Some(app) = &options.app {
            client.start_app(app);
        }
        Ok(client)
    }

    /// The id of this client's virtual display on the phone, once known (app windows only).
    pub fn display_id(&self) -> Option<u32> {
        *self.display_id.lock().unwrap()
    }

    /// Starts an app (by package) on this client's virtual display.
    pub fn start_app(&self, package: &str) {
        let name = &package.as_bytes()[..package.len().min(255)];
        let mut msg = vec![16u8, name.len() as u8];
        msg.extend_from_slice(name);
        self.send(&msg);
    }

    /// Resizes this client's virtual display (in pixels), e.g. when its window is resized; the app
    /// relays out and the video changes size with it.
    pub fn resize(&self, width: u32, height: u32) {
        let mut msg = vec![21u8];
        msg.extend_from_slice(&(width.min(u16::MAX as u32) as u16).to_be_bytes());
        msg.extend_from_slice(&(height.min(u16::MAX as u32) as u16).to_be_bytes());
        self.send(&msg);
    }

    /// A touch (one finger, as scrcpy's mouse) at `(x, y)` in video pixels.
    pub fn touch(&self, action: Touch, x: f32, y: f32) {
        let Some(position) = self.position(x, y) else { return };
        let (action, pressure, button) = match action {
            Touch::Down => (0u8, 0xffffu16, 1i32),
            Touch::Up => (1, 0, 1),
            Touch::Move => (2, 0xffff, 0),
            // MotionEvent.ACTION_HOVER_MOVE: scrcpy sends it as a mouse, not a finger.
            Touch::Hover => (7, 0, 0),
        };
        let buttons: i32 = if action == 1 || action == 7 { 0 } else { 1 };
        let mut msg = vec![2u8, action];
        msg.extend_from_slice(&u64::MAX.to_be_bytes()); // the mouse pointer
        msg.extend_from_slice(&position);
        msg.extend_from_slice(&pressure.to_be_bytes());
        msg.extend_from_slice(&button.to_be_bytes());
        msg.extend_from_slice(&buttons.to_be_bytes());
        self.send(&msg);
    }

    /// A finger, one of several: `id` tells them apart. The phone turns fingers that are down
    /// together into one multi-touch gesture. Positions outside the video are moved to its edge, so
    /// a finger that's down always moves and lifts.
    pub fn finger(&self, id: u64, action: Touch, x: f32, y: f32) {
        let (width, height) = self.size();
        if width == 0 || height == 0 {
            return;
        }
        let Some(position) = self.position(x.clamp(0.0, width as f32 - 1.0), y.clamp(0.0, height as f32 - 1.0)) else { return };
        if let Some(msg) = finger_message(id, action, &position) {
            self.send(&msg);
        }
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

/// The display id in the server's "New display: 1080x1920/320 (id=12)" line.
fn parse_display_id(line: &str) -> Option<u32> {
    let rest = line.split_once("New display:")?.1;
    rest.split_once("(id=")?.1.split(')').next()?.trim().parse().ok()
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
fn read_video(video: &mut TcpStream, size: &Mutex<(u32, u32)>, software: bool, on_event: &impl Fn(Event)) -> Result<()> {
    let mut decoder = VideoDecoder::new(software)?;
    let mut config: Vec<u8> = Vec::new();
    loop {
        let mut header = [0u8; 12];
        video.read_exact(&mut header)?;
        if header[0] & 0x80 != 0 {
            // A session packet: a new capture (the phone rotated, or the display was resized).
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
        if let Some(picture) = decoder.decode(&packet)? {
            on_event(Event::Frame(picture));
        }
    }
}

/// VideoToolbox where possible, OpenH264 otherwise (and if VideoToolbox gives up on the stream).
enum VideoDecoder {
    #[cfg(target_os = "macos")]
    Hardware(crate::videotoolbox::Decoder),
    Software(openh264::decoder::Decoder, Vec<u8>),
}

impl VideoDecoder {
    fn new(software: bool) -> Result<Self> {
        #[cfg(target_os = "macos")]
        if !software {
            return Ok(VideoDecoder::Hardware(crate::videotoolbox::Decoder::new()));
        }
        let _ = software;
        Self::software()
    }

    fn software() -> Result<Self> {
        let decoder = openh264::decoder::Decoder::new().map_err(|e| CoreError::Failed(format!("H.264 decoder: {e}")))?;
        Ok(VideoDecoder::Software(decoder, Vec::new()))
    }

    fn decode(&mut self, packet: &[u8]) -> Result<Option<Picture>> {
        match self {
            #[cfg(target_os = "macos")]
            VideoDecoder::Hardware(decoder) => match decoder.decode(packet) {
                Ok(picture) => Ok(picture.map(Picture::Gpu)),
                Err(e) => {
                    eprintln!("VideoToolbox can't decode this stream ({e}); decoding in software");
                    *self = Self::software()?;
                    self.decode(packet)
                }
            },
            VideoDecoder::Software(decoder, rgba) => {
                let decoded = match decoder.decode(packet) {
                    Ok(Some(yuv)) => yuv,
                    Ok(None) => return Ok(None),
                    Err(e) => {
                        // A broken packet shouldn't end the stream; the next key frame recovers.
                        eprintln!("decode: {e}");
                        return Ok(None);
                    }
                };
                let (width, height) = decoded.dimensions();
                rgba.resize(width * height * 4, 0);
                decoded.write_rgba8(rgba);
                Ok(Some(Picture::Rgba(Frame { width: width as u32, height: height as u32, rgba: rgba.clone() })))
            }
        }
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

/// The phone's sound, played on the computer: an audio-only scrcpy connection (Android 11+).
/// While it runs the phone doesn't play the sound itself. Samples are 48 kHz stereo, 16-bit,
/// interleaved, passed to `on_samples` on a background thread; `None` when the stream ends.
pub struct Audio {
    server: Mutex<Child>,
    socket: TcpStream,
    stopped: Arc<AtomicBool>,
}

const CODEC_RAW: u32 = 0x0072_6177;
pub const AUDIO_RATE: u32 = 48_000;

impl Audio {
    pub(crate) fn start(adb: Adb, serial: &str, server_path: &str, on_samples: impl Fn(Option<&[i16]>) + Send + 'static) -> Result<Audio> {
        let scid = random_scid();
        let device_server = device_server_path(scid);
        adb.run(Some(serial), &["push", server_path, &device_server], Duration::from_secs(30))?;
        let socket = format!("localabstract:scrcpy_{scid:08x}");
        let port = free_port()?;
        adb.run(Some(serial), &["forward", &format!("tcp:{port}"), &socket], Duration::from_secs(10))?;
        let args = [
            "-s".to_string(),
            serial.to_string(),
            "shell".into(),
            format!("CLASSPATH={device_server}"),
            "app_process".into(),
            "/".into(),
            "com.genymobile.scrcpy.Server".into(),
            SERVER_VERSION.into(),
            format!("scid={scid:08x}"),
            "log_level=info".into(),
            "tunnel_forward=true".into(),
            "video=false".into(),
            "control=false".into(),
            "audio=true".into(),
            // Raw PCM: nothing to decode, and plenty of room for it over USB or Wi-Fi.
            "audio_codec=raw".into(),
            "send_device_meta=false".into(),
            "cleanup=true".into(),
        ];
        let mut server = command(&adb.path).args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        // The only socket: the server sends a byte on it once listening.
        let start = Instant::now();
        let mut audio = loop {
            if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) {
                let mut dummy = [0u8; 1];
                if stream.read_exact(&mut dummy).is_ok() {
                    break stream;
                }
            }
            if start.elapsed() > Duration::from_secs(10) {
                let _ = server.kill();
                let _ = adb.run(Some(serial), &["forward", "--remove", &format!("tcp:{port}")], Duration::from_secs(5));
                let _ = adb.run(Some(serial), &["shell", "rm", "-f", &device_server], Duration::from_secs(5));
                return Err(CoreError::Failed("The phone's sound didn't start".into()));
            }
            thread::sleep(Duration::from_millis(100));
        };
        let _ = adb.run(Some(serial), &["forward", "--remove", &format!("tcp:{port}")], Duration::from_secs(5));
        match read_u32(&mut audio)? {
            CODEC_RAW => {}
            0 => {
                let _ = server.kill();
                return Err(CoreError::Failed("This phone can't share its sound (it needs Android 11 or later)".into()));
            }
            other => {
                let _ = server.kill();
                return Err(CoreError::Failed(format!("The phone's sound failed to start ({other:#x})")));
            }
        }
        let stopped = Arc::new(AtomicBool::new(false));
        {
            let mut audio = audio.try_clone()?;
            thread::spawn(move || {
                let mut header = [0u8; 12];
                let mut bytes = Vec::new();
                let mut samples = Vec::new();
                while audio.read_exact(&mut header).is_ok() {
                    let size = u32::from_be_bytes([header[8], header[9], header[10], header[11]]) as usize;
                    bytes.resize(size, 0);
                    if audio.read_exact(&mut bytes).is_err() {
                        break;
                    }
                    // Config packets (the top bit of the first header word) carry no samples.
                    if header[0] & 0x80 != 0 {
                        continue;
                    }
                    samples.clear();
                    samples.extend(bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
                    on_samples(Some(&samples));
                }
                on_samples(None);
            });
        }
        Ok(Audio { server: Mutex::new(server), socket: audio, stopped })
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        let _ = self.socket.shutdown(Shutdown::Both);
        let _ = self.server.lock().unwrap().kill();
    }
}

/// scrcpy's touch message for a finger: no mouse buttons. Fingers don't hover.
fn finger_message(id: u64, action: Touch, position: &[u8]) -> Option<Vec<u8>> {
    let (action, pressure) = match action {
        Touch::Down => (0u8, 0xffffu16),
        Touch::Up => (1, 0),
        Touch::Move => (2, 0xffff),
        Touch::Hover => return None,
    };
    let mut msg = vec![2u8, action];
    msg.extend_from_slice(&id.to_be_bytes());
    msg.extend_from_slice(position);
    msg.extend_from_slice(&pressure.to_be_bytes());
    msg.extend_from_slice(&[0; 8]); // action button, buttons
    Some(msg)
}

fn free_port() -> Result<u16> {
    Ok(TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port())
}

#[cfg(test)]
mod tests {
    #[test]
    fn display_ids() {
        assert_eq!(super::parse_display_id("[server] INFO: New display: 1000x600/320 (id=14)"), Some(14));
        assert_eq!(super::parse_display_id("[server] INFO: Device: Xiaomi"), None);
    }

    use super::*;

    #[test]
    fn finger_messages() {
        // scrcpy's INJECT_TOUCH_EVENT is 32 bytes: type, action, id, position (12), pressure, buttons.
        let msg = finger_message(7, Touch::Down, &[9; 12]).unwrap();
        assert_eq!(msg.len(), 32);
        assert_eq!(msg[..2], [2, 0]);
        assert_eq!(msg[2..10], 7u64.to_be_bytes());
        assert_eq!(msg[22..24], [0xff, 0xff]);
        assert_eq!(finger_message(7, Touch::Up, &[9; 12]).unwrap()[22..24], [0, 0]);
        assert!(finger_message(7, Touch::Hover, &[9; 12]).is_none());
    }

    #[test]
    fn scroll_encoding() {
        assert_eq!(scroll_fixed(16.0), i16::MAX);
        assert_eq!(scroll_fixed(-16.0), i16::MIN);
        assert_eq!(scroll_fixed(1.0), 2048);
        assert_eq!(scroll_fixed(0.0), 0);
    }
}
