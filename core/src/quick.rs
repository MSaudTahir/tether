//! The phone's quick settings over adb: connectivity, display and sound, read in one go.

use crate::{QuickSettings, QuickToggle, Volume, VolumeStream};

/// One shell command printing "name=value" lines for `parse`.
pub const READ: &str = "for k in global:wifi_on global:bluetooth_on global:mobile_data global:airplane_mode_on \
secure:location_mode system:accelerometer_rotation global:low_power global:zen_mode global:stay_on_while_plugged_in \
system:show_touches system:screen_brightness system:screen_brightness_float system:screen_brightness_mode \
system:screen_off_timeout system:font_scale global:window_animation_scale; do echo \"${k#*:}=$(settings get ${k%%:*} ${k#*:})\"; done; \
echo \"night=$(cmd uimode night)\"; \
for s in 3 2 5 4; do echo \"volume$s=$(cmd media_session volume --stream $s --get 2>&1 | grep 'volume is')\"; done";

pub fn parse(out: &str) -> QuickSettings {
    let get = |name: &str| {
        out.lines().find_map(|l| l.strip_prefix(&format!("{name}="))).map(str::trim).filter(|v| !v.is_empty() && *v != "null")
    };
    let on = |name: &str| get(name).and_then(|v| v.parse::<i64>().ok()).is_some_and(|v| v != 0);
    let float = |name: &str| get(name).and_then(|v| v.parse::<f32>().ok());
    let brightness = float("screen_brightness_float").or_else(|| float("screen_brightness").map(|b| b / 255.0)).unwrap_or(0.5);
    let volumes = [(VolumeStream::Media, 3), (VolumeStream::Ring, 2), (VolumeStream::Notification, 5), (VolumeStream::Alarm, 4)]
        .into_iter()
        .filter_map(|(stream, id)| {
            // "[V] volume is 30 in range [0..150]"
            let line = get(&format!("volume{id}"))?;
            let level = line.split("volume is ").nth(1)?.split_whitespace().next()?.parse().ok()?;
            let max = line.split("..").nth(1)?.trim_end_matches(']').trim().parse().ok()?;
            Some(Volume { stream, level, max })
        })
        .collect();
    QuickSettings {
        // wifi_on: 1 on, 2 on in airplane mode, 3 off in airplane mode.
        wifi: matches!(get("wifi_on"), Some("1") | Some("2")),
        bluetooth: on("bluetooth_on"),
        mobile_data: on("mobile_data"),
        airplane: on("airplane_mode_on"),
        location: on("location_mode"),
        auto_rotate: on("accelerometer_rotation"),
        battery_saver: on("low_power"),
        dark_mode: get("night").is_some_and(|n| n.ends_with("yes")),
        do_not_disturb: on("zen_mode"),
        stay_awake: on("stay_on_while_plugged_in"),
        show_touches: on("show_touches"),
        brightness: brightness.clamp(0.0, 1.0),
        auto_brightness: on("screen_brightness_mode"),
        screen_timeout_seconds: get("screen_off_timeout").and_then(|v| v.parse::<u64>().ok()).map_or(0, |ms| (ms / 1000) as u32),
        font_scale: float("font_scale").unwrap_or(1.0),
        animation_scale: float("window_animation_scale").unwrap_or(1.0),
        volumes,
    }
}

/// The shell command that turns `toggle` on or off. Newer commands first, older ones as fallbacks.
pub fn toggle_command(toggle: QuickToggle, on: bool) -> String {
    let (en, yes) = (if on { "enable" } else { "disable" }, if on { "1" } else { "0" });
    match toggle {
        QuickToggle::Wifi => format!("cmd wifi set-wifi-enabled {en}d 2>/dev/null || svc wifi {en}"),
        QuickToggle::Bluetooth => format!("cmd bluetooth_manager {en} 2>/dev/null || svc bluetooth {en}"),
        QuickToggle::MobileData => format!("svc data {en}"),
        QuickToggle::Airplane => format!("cmd connectivity airplane-mode {en}"),
        QuickToggle::Location => format!("cmd location set-location-enabled {on} 2>/dev/null || settings put secure location_mode {}", if on { 3 } else { 0 }),
        QuickToggle::AutoRotate => format!("settings put system accelerometer_rotation {yes}"),
        QuickToggle::BatterySaver => format!("cmd power set-mode {yes} 2>/dev/null || settings put global low_power {yes}"),
        QuickToggle::DarkMode => format!("cmd uimode night {}", if on { "yes" } else { "no" }),
        QuickToggle::DoNotDisturb => format!("cmd notification set_dnd {}", if on { "on" } else { "off" }),
        // 7 = on AC, USB and wireless charging.
        QuickToggle::StayAwake => format!("settings put global stay_on_while_plugged_in {}", if on { 7 } else { 0 }),
        QuickToggle::ShowTouches => format!("settings put system show_touches {yes}"),
        QuickToggle::AutoBrightness => format!("settings put system screen_brightness_mode {yes}"),
    }
}

pub fn stream_id(stream: VolumeStream) -> u32 {
    match stream {
        VolumeStream::Media => 3,
        VolumeStream::Ring => 2,
        VolumeStream::Notification => 5,
        VolumeStream::Alarm => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads() {
        let out = "wifi_on=1\nbluetooth_on=0\nmobile_data=1\nairplane_mode_on=0\nlocation_mode=3\naccelerometer_rotation=0\n\
low_power=0\nzen_mode=1\nstay_on_while_plugged_in=7\nshow_touches=null\nscreen_brightness=61\nscreen_brightness_float=0.11382511\n\
screen_brightness_mode=1\nscreen_off_timeout=60000\nfont_scale=1.15\nwindow_animation_scale=null\nnight=Night mode: yes\n\
volume3=[V] volume is 30 in range [0..150]\nvolume2=\n";
        let q = parse(out);
        assert!(q.wifi && !q.bluetooth && q.mobile_data && q.location && q.do_not_disturb && q.stay_awake && q.dark_mode && q.auto_brightness);
        assert!(!q.show_touches && !q.auto_rotate);
        assert!((q.brightness - 0.1138).abs() < 0.001);
        assert_eq!(q.screen_timeout_seconds, 60);
        assert_eq!(q.font_scale, 1.15);
        assert_eq!(q.animation_scale, 1.0);
        assert_eq!(q.volumes, vec![Volume { stream: VolumeStream::Media, level: 30, max: 150 }]);
    }

    #[test]
    fn wifi_commands() {
        assert_eq!(toggle_command(QuickToggle::Wifi, true), "cmd wifi set-wifi-enabled enabled 2>/dev/null || svc wifi enable");
        assert_eq!(toggle_command(QuickToggle::Wifi, false), "cmd wifi set-wifi-enabled disabled 2>/dev/null || svc wifi disable");
    }
}
