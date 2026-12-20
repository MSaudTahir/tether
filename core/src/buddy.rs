//! Tether Buddy: the optional companion app (see buddy/). Installed and enabled over adb, it does
//! what adb alone can't: runs notifications' own actions (with replies) and clears them, and reads
//! and controls media sessions with their album art.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use base64::Engine;

use crate::adb::Adb;
use crate::{apps, BuddyState, NotificationAction, NowPlaying, Result};

const APK: &[u8] = include_bytes!("../../buddy/buddy.apk");
/// buddy/AndroidManifest.xml's versionCode.
const VERSION: u32 = 3;
const PACKAGE: &str = "io.github.msaudtahir.tether.buddy";
const LISTENER: &str = "io.github.msaudtahir.tether.buddy/.Listener";

pub fn state(adb: &Adb, serial: &str) -> Result<BuddyState> {
    let out = adb.text(
        Some(serial),
        &["shell", &format!("dumpsys package {PACKAGE} | grep -m1 versionCode=; echo; settings get secure enabled_notification_listeners")],
    )?;
    Ok(parse_state(&out))
}

/// `out` is dumpsys's "versionCode=1 minSdk=21 ..." line (none if not installed), then the enabled
/// notification listeners ("pkg/cls:pkg/cls").
fn parse_state(out: &str) -> BuddyState {
    let installed = out.split_whitespace().find_map(|w| w.strip_prefix("versionCode=")).and_then(|v| v.parse::<u32>().ok());
    let enabled = out.lines().last().unwrap_or("").split(':').any(|c| c.trim().starts_with(&format!("{PACKAGE}/")));
    match installed {
        None => BuddyState::NotInstalled,
        Some(v) if v < VERSION => BuddyState::Outdated,
        Some(_) if !enabled => BuddyState::Disabled,
        Some(_) => BuddyState::Ready,
    }
}

/// Installs (or updates) Buddy and enables it as a notification listener.
pub fn install(adb: &Adb, data_dir: &Path, serial: &str) -> Result<()> {
    let apk = data_dir.join("buddy.apk");
    fs::create_dir_all(data_dir)?;
    fs::write(&apk, APK)?;
    adb.install(serial, &apk.to_string_lossy())?;
    adb.shell(serial, &format!("cmd notification allow_listener {LISTENER}"))
}

/// Runs the notification's own action through Buddy, on `display` if given (an app window's
/// virtual display) or on the phone's screen; false if Buddy isn't ready or the notification is gone.
pub fn open_notification(adb: &Adb, data_dir: &Path, serial: &str, key: &str, display: Option<u32>) -> Result<bool> {
    // The key goes through the device shell: quote it.
    let quoted = format!("'{}'", key.replace('\'', r"'\''"));
    let display = display.map(|d| d.to_string());
    let mut args = vec!["notification", quoted.as_str()];
    if let Some(display) = &display {
        args.push(display);
    }
    let out = apps::helper(adb, data_dir, serial, &args)?;
    Ok(out.lines().any(|l| l.trim() == "ok"))
}

/// A value in Buddy's reply (see the helper's printBundle).
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Text(String),
    Number(String),
    Bytes(Vec<u8>),
    List(Vec<String>),
    Flags(Vec<bool>),
}

impl Value {
    fn text(&self) -> Option<&str> {
        match self {
            Value::Text(t) | Value::Number(t) => Some(t),
            _ => None,
        }
    }
}

type Reply = HashMap<String, Value>;

/// Calls one of Buddy's methods through the helper.
fn call(adb: &Adb, data_dir: &Path, serial: &str, method: &str, arg: Option<&str>) -> Result<Reply> {
    let encoded = arg.map(|a| base64::engine::general_purpose::STANDARD.encode(a.as_bytes()));
    let mut args = vec!["buddy", method];
    if let Some(encoded) = &encoded {
        args.push(encoded);
    }
    Ok(parse_reply(&apps::helper(adb, data_dir, serial, &args)?))
}

fn parse_reply(out: &str) -> Reply {
    let b64 = |s: &str| base64::engine::general_purpose::STANDARD.decode(s.trim()).unwrap_or_default();
    let mut reply = Reply::new();
    for line in out.lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(key), Some(kind), Some(value)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let value = match kind {
            "s" => Value::Text(String::from_utf8_lossy(&b64(value)).into_owned()),
            "n" => Value::Number(value.trim().to_string()),
            "b" => Value::Bytes(b64(value)),
            "a" => Value::List(value.split(',').filter(|v| !v.is_empty()).map(|v| String::from_utf8_lossy(&b64(v)).into_owned()).collect()),
            "z" => Value::Flags(value.split(',').map(|v| v.trim() == "true").collect()),
            _ => continue,
        };
        reply.insert(key.to_string(), value);
    }
    reply
}

fn ok(reply: &Reply) -> bool {
    reply.get("ok").and_then(Value::text) == Some("true")
}

/// The actions of each current notification, by key.
pub fn actions(adb: &Adb, data_dir: &Path, serial: &str) -> Result<HashMap<String, Vec<NotificationAction>>> {
    let reply = call(adb, data_dir, serial, "actions", None)?;
    let mut all = HashMap::new();
    let Some(Value::List(keys)) = reply.get("keys") else { return Ok(all) };
    for (i, key) in keys.iter().enumerate() {
        let titles = match reply.get(&format!("titles{i}")) {
            Some(Value::List(t)) => t.clone(),
            _ => Vec::new(),
        };
        let inputs = match reply.get(&format!("inputs{i}")) {
            Some(Value::Flags(f)) => f.clone(),
            _ => Vec::new(),
        };
        let actions = titles.into_iter().enumerate().map(|(a, title)| NotificationAction { title, reply: inputs.get(a).copied().unwrap_or(false) }).collect();
        all.insert(key.clone(), actions);
    }
    Ok(all)
}

/// Runs action `index` of a notification, with `reply` as the text if the action takes one.
pub fn run_action(adb: &Adb, data_dir: &Path, serial: &str, key: &str, index: u32, reply: Option<&str>) -> Result<bool> {
    let reply = reply.map(|r| base64::engine::general_purpose::STANDARD.encode(r.as_bytes())).unwrap_or_default();
    Ok(ok(&call(adb, data_dir, serial, "action", Some(&format!("{key}\n{index}\n{reply}")))?))
}

pub fn dismiss(adb: &Adb, data_dir: &Path, serial: &str, key: &str) -> Result<bool> {
    Ok(ok(&call(adb, data_dir, serial, "dismiss", Some(key))?))
}

/// The playing (or last active) media session; its album art is saved under `data_dir`.
pub fn media(adb: &Adb, data_dir: &Path, serial: &str) -> Result<Option<NowPlaying>> {
    let reply = call(adb, data_dir, serial, "media", None)?;
    let text = |k: &str| reply.get(k).and_then(Value::text).unwrap_or_default().to_string();
    let number = |k: &str| reply.get(k).and_then(Value::text).and_then(|v| v.parse::<i64>().ok());
    if text("package").is_empty() {
        return Ok(None);
    }
    let mut art_path = None;
    if let Some(Value::Bytes(png)) = reply.get("art") {
        // Named by content, so a UI showing the old art never sees a half-written file.
        let hash = png.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3));
        let dir = data_dir.join("art");
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{hash:016x}.png"));
        if !path.exists() {
            fs::write(&path, png)?;
        }
        art_path = Some(path.to_string_lossy().into_owned());
    }
    Ok(Some(NowPlaying {
        package: text("package"),
        title: text("title"),
        artist: text("artist"),
        album: text("album"),
        // PlaybackState.STATE_PLAYING
        playing: number("state") == Some(3),
        position_ms: number("position").map(|p| p.max(0) as u64),
        duration_ms: number("duration").filter(|d| *d > 0).map(|d| d as u64),
        art_path,
    }))
}

/// "toggle", "play", "pause", "next", "previous" or "seek:<ms>".
pub fn media_control(adb: &Adb, data_dir: &Path, serial: &str, action: &str) -> Result<bool> {
    Ok(ok(&call(adb, data_dir, serial, "media_control", Some(action))?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies() {
        let out = "version\tn\t2\nlistening\tn\ttrue\ntitle\ts\tSGVsbG8=\nkeys\ta\tYQ==,Yg==\ninputs0\tz\ttrue,false\nart\tb\tAAE=\nnoise\n";
        let reply = parse_reply(out);
        assert_eq!(reply["title"], Value::Text("Hello".into()));
        assert_eq!(reply["keys"], Value::List(vec!["a".into(), "b".into()]));
        assert_eq!(reply["inputs0"], Value::Flags(vec![true, false]));
        assert_eq!(reply["art"], Value::Bytes(vec![0, 1]));
        assert_eq!(reply["listening"].text(), Some("true"));
    }

    #[test]
    fn states() {
        let installed = "    versionCode=3 minSdk=21 targetSdk=34\n\n";
        assert_eq!(parse_state("\n\ncom.other/.L"), BuddyState::NotInstalled);
        assert_eq!(parse_state(&format!("{installed}com.other/.L")), BuddyState::Disabled);
        assert_eq!(parse_state(&format!("{installed}com.other/.L:{LISTENER}")), BuddyState::Ready);
        assert_eq!(parse_state("    versionCode=2 minSdk=21\n\nnull"), BuddyState::Outdated);
    }
}
