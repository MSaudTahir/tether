//! What's playing on the phone, and its play/pause, next and previous. Read from `dumpsys
//! media_session` (nothing installed); Tether Buddy adds album art, duration and seeking.

use crate::NowPlaying;

/// The playing session in `dumpsys media_session`, or else the last active one with something loaded.
pub fn parse(out: &str) -> Option<NowPlaying> {
    let mut sessions = Vec::new();
    let mut current: Option<Session> = None;
    for line in out.lines() {
        let line = line.trim();
        if let Some(package) = line.strip_prefix("package=") {
            sessions.extend(current.take());
            current = Some(Session { package: package.to_string(), ..Session::default() });
            continue;
        }
        let Some(session) = current.as_mut() else { continue };
        if let Some(active) = line.strip_prefix("active=") {
            session.active = active == "true";
        } else if let Some(state) = line.strip_prefix("state=PlaybackState {") {
            session.state = field(state, "state=").and_then(|s| s.parse().ok()).unwrap_or(0);
            session.position = field(state, "position=").and_then(|p| p.parse().ok());
        } else if let Some(description) = line.strip_prefix("metadata: size=").and_then(|m| m.split_once("description=")).map(|(_, d)| d) {
            session.description = Some(description.to_string());
        }
    }
    sessions.extend(current);
    // 3 = PlaybackState.STATE_PLAYING.
    let pick = sessions.iter().find(|s| s.state == 3 && s.description.is_some()).or_else(|| sessions.iter().find(|s| s.active && s.description.is_some()))?;
    // "Title, Artist, Album" (titles with commas split wrongly; Buddy gets the real fields).
    let description = pick.description.as_deref().unwrap_or_default();
    let mut parts = description.splitn(3, ", ").map(|p| if p == "null" { String::new() } else { p.to_string() });
    Some(NowPlaying {
        package: pick.package.clone(),
        title: parts.next().unwrap_or_default(),
        artist: parts.next().unwrap_or_default(),
        album: parts.next().unwrap_or_default(),
        playing: pick.state == 3,
        position_ms: pick.position,
        duration_ms: None,
        art_path: None,
    })
}

#[derive(Default)]
struct Session {
    package: String,
    active: bool,
    state: u32,
    position: Option<u64>,
    description: Option<String>,
}

/// `name`'s value in "state=2, position=31882, buffered position=0, ...".
fn field<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.split(", ").find_map(|f| f.trim().strip_prefix(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = "Global priority session is com.android.server.telecom/HeadsetMediaButton (userId=0)
  HeadsetMediaButton com.android.server.telecom/HeadsetMediaButton (userId=0)
    package=com.android.server.telecom
    active=false
    state=null
    metadata: null
  Sessions Stack - have 1 sessions:
    androidx.media3.session.id.com.apple.android.music com.apple.android.music/x (userId=0)
      package=com.apple.android.music
      active=true
      state=PlaybackState {state=2, position=31882, buffered position=0, speed=0.0, updated=262139927, actions=7340029}
      metadata: size=44, description=Riha, Anuv Jain, Riha - Single
";

    #[test]
    fn paused_session() {
        let playing = parse(DUMP).unwrap();
        assert_eq!(playing.package, "com.apple.android.music");
        assert_eq!((playing.title.as_str(), playing.artist.as_str(), playing.album.as_str()), ("Riha", "Anuv Jain", "Riha - Single"));
        assert!(!playing.playing);
        assert_eq!(playing.position_ms, Some(31882));
    }

    #[test]
    fn nothing_playing() {
        assert!(parse("  package=com.x\n  active=false\n  metadata: null\n").is_none());
    }
}
