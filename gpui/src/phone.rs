//! The phone's live state, shared by the desktop's taskbar, panels and Settings: its details,
//! quick settings, what's playing and its notifications. Kept current in the background; changes
//! show at once and go to the phone off the UI thread.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Context, Task};

use crate::audio::PhoneAudio;
use tether_core::{BuddyState, Core, DeviceInfo, MediaAction, NowPlaying, PhoneNotification, QuickSettings, QuickToggle, VolumeStream};

/// A slider setting.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Level {
    Brightness,
    Volume(VolumeStream),
}

pub struct Phone {
    pub core: Arc<Core>,
    pub serial: String,
    pub info: Option<DeviceInfo>,
    pub quick: Option<QuickSettings>,
    pub playing: Option<NowPlaying>,
    /// When `playing` was read, to move its position on between reads.
    playing_at: Instant,
    pub notifications: Vec<PhoneNotification>,
    pub buddy: Option<BuddyState>,
    /// Ignore polled quick settings for a moment after a change here, so they don't jump back.
    changed_at: Option<Instant>,
    /// The latest value of each slider being dragged, and which are being sent.
    pending: Vec<(Level, f32)>,
    sending: HashSet<Level>,
    _poll: Option<Task<()>>,
    /// The phone's sound, playing on the computer.
    pub audio: Option<PhoneAudio>,
    pub audio_starting: bool,
    pub audio_error: Option<String>,
}

impl Phone {
    pub fn new(core: Arc<Core>, serial: String, cx: &mut Context<Self>) -> Self {
        let mut phone = Phone {
            core,
            serial,
            info: None,
            quick: None,
            playing: None,
            playing_at: Instant::now(),
            notifications: Vec::new(),
            buddy: None,
            changed_at: None,
            pending: Vec::new(),
            sending: HashSet::new(),
            _poll: None,
            audio: None,
            audio_starting: false,
            audio_error: None,
        };
        phone._poll = Some(cx.spawn(async move |this, cx| {
            let mut tick = 0u64;
            let mut minute = chrono::Local::now().format("%H:%M").to_string();
            loop {
                let Ok((core, serial)) = this.read_with(cx, |this, _| (this.core.clone(), this.serial.clone())) else { break };
                // Notifications and media every 4 s, quick settings every 12 s, details every 60 s.
                if tick.is_multiple_of(4) {
                    let (info_due, quick_due) = (tick.is_multiple_of(60), tick.is_multiple_of(12));
                    let read = cx
                        .background_executor()
                        .spawn(async move {
                            let buddy = core.buddy_state(serial.clone()).ok();
                            let notifications = core.notifications(serial.clone()).ok();
                            let playing = core.now_playing(serial.clone()).ok();
                            let quick = if quick_due { core.quick_settings(serial.clone()).ok() } else { None };
                            let info = if info_due { core.device_info(serial).ok() } else { None };
                            (buddy, notifications, playing, quick, info)
                        })
                        .await;
                    let alive = this.update(cx, |this, cx| {
                        let (buddy, notifications, playing, quick, info) = read;
                        if buddy.is_some() {
                            this.buddy = buddy;
                        }
                        if let Some(list) = notifications {
                            this.notifications = list;
                        }
                        if let Some(playing) = playing {
                            this.playing = playing;
                            this.playing_at = Instant::now();
                        }
                        if quick.is_some() && !this.recently_changed() {
                            this.quick = quick;
                        }
                        if info.is_some() {
                            this.info = info;
                        }
                        this.tidy();
                        cx.notify();
                    });
                    if alive.is_err() {
                        break;
                    }
                } else {
                    // The clock, and the position of what's playing.
                    let now = chrono::Local::now().format("%H:%M").to_string();
                    let playing = this.read_with(cx, |this, _| this.playing.as_ref().is_some_and(|p| p.playing)).unwrap_or(false);
                    if playing || now != minute {
                        minute = now;
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            break;
                        }
                    }
                }
                tick += 1;
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        }));
        phone
    }

    /// Plays the phone's sound on the computer, or gives it back to the phone.
    pub fn toggle_audio(&mut self, cx: &mut Context<Self>) {
        if self.audio.take().is_some() || self.audio_starting {
            cx.notify();
            return;
        }
        self.audio_starting = true;
        self.audio_error = None;
        cx.notify();
        let (core, serial) = (self.core.clone(), self.serial.clone());
        let ended = Arc::new(std::sync::Mutex::new(None::<String>));
        let ended_by_audio = ended.clone();
        cx.spawn(async move |this, cx| {
            let started = cx
                .background_executor()
                .spawn(async move { PhoneAudio::start(core, serial, move |reason| *ended_by_audio.lock().unwrap() = Some(reason)) })
                .await;
            if let Err(e) = &started {
                eprintln!("Phone sound didn't start: {e}");
            }
            let _ = this.update(cx, |this, cx| {
                this.audio_starting = false;
                match started {
                    Ok(audio) => this.audio = Some(audio),
                    Err(e) => this.audio_error = Some(e),
                }
                cx.notify();
            });
            // Stopped by itself (unplugged, the phone stopped it): show it as off.
            loop {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                let reason = ended.lock().unwrap().take();
                let Ok(playing) = this.update(cx, |this, cx| {
                    if let Some(reason) = reason {
                        if this.audio.take().is_some() {
                            this.audio_error = Some(reason);
                            cx.notify();
                        }
                    }
                    this.audio.is_some()
                }) else { break };
                if !playing {
                    break;
                }
            }
        })
        .detach();
    }

    /// A media player's notification repeats what's playing (shown on its own): leave it out.
    fn tidy(&mut self) {
        if let Some(playing) = &self.playing {
            self.notifications.retain(|n| !(n.package == playing.package && (n.title == playing.title || n.actions.is_empty() && n.text == playing.artist)));
        }
    }

    fn recently_changed(&self) -> bool {
        self.changed_at.is_some_and(|t| t.elapsed() < Duration::from_secs(4))
    }

    pub fn buddy_ready(&self) -> bool {
        self.buddy == Some(BuddyState::Ready)
    }

    /// Re-reads the quick settings now (when their panel opens).
    pub fn refresh_quick(&mut self, cx: &mut Context<Self>) {
        let (core, serial) = (self.core.clone(), self.serial.clone());
        cx.spawn(async move |this, cx| {
            let quick = cx.background_executor().spawn(async move { core.quick_settings(serial).ok() }).await;
            let _ = this.update(cx, |this, cx| {
                if quick.is_some() && !this.recently_changed() {
                    this.quick = quick;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Re-reads notifications and what's playing now (after acting on them).
    pub fn refresh_soon(&mut self, cx: &mut Context<Self>) {
        let (core, serial) = (self.core.clone(), self.serial.clone());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(600)).await;
            let read = cx.background_executor().spawn(async move { (core.notifications(serial.clone()).ok(), core.now_playing(serial).ok()) }).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(list) = read.0 {
                    this.notifications = list;
                }
                if let Some(playing) = read.1 {
                    this.playing = playing;
                    this.playing_at = Instant::now();
                }
                this.tidy();
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs `work` on the phone off the UI thread.
    pub fn run(&self, work: impl FnOnce(&Core, String) + Send + 'static, cx: &mut Context<Self>) {
        let (core, serial) = (self.core.clone(), self.serial.clone());
        cx.background_executor().spawn(async move { work(&core, serial) }).detach();
    }

    pub fn toggle(&mut self, toggle: QuickToggle, cx: &mut Context<Self>) {
        let Some(quick) = &mut self.quick else { return };
        let flag = match toggle {
            QuickToggle::Wifi => &mut quick.wifi,
            QuickToggle::Bluetooth => &mut quick.bluetooth,
            QuickToggle::MobileData => &mut quick.mobile_data,
            QuickToggle::Airplane => &mut quick.airplane,
            QuickToggle::Location => &mut quick.location,
            QuickToggle::AutoRotate => &mut quick.auto_rotate,
            QuickToggle::BatterySaver => &mut quick.battery_saver,
            QuickToggle::DarkMode => &mut quick.dark_mode,
            QuickToggle::DoNotDisturb => &mut quick.do_not_disturb,
            QuickToggle::StayAwake => &mut quick.stay_awake,
            QuickToggle::ShowTouches => &mut quick.show_touches,
            QuickToggle::AutoBrightness => &mut quick.auto_brightness,
        };
        *flag = !*flag;
        let on = *flag;
        self.changed_at = Some(Instant::now());
        cx.notify();
        let (core, serial) = (self.core.clone(), self.serial.clone());
        cx.spawn(async move |this, cx| {
            cx.background_executor().spawn(async move { core.set_quick_toggle(serial, toggle, on) }).await.ok();
            // Some take a moment (Wi-Fi, Bluetooth): read back what the phone really did.
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let _ = this.update(cx, |this, cx| {
                this.changed_at = None;
                this.refresh_quick(cx);
            });
        })
        .detach();
    }

    pub fn level(&self, level: Level) -> f32 {
        let Some(quick) = &self.quick else { return 0.0 };
        match level {
            Level::Brightness => quick.brightness,
            Level::Volume(stream) => quick.volumes.iter().find(|v| v.stream == stream).map_or(0.0, |v| if v.max == 0 { 0.0 } else { v.level as f32 / v.max as f32 }),
        }
    }

    /// A slider moved: shows it now and sends the latest value, one at a time.
    pub fn set_level(&mut self, level: Level, fraction: f32, cx: &mut Context<Self>) {
        let fraction = fraction.clamp(0.0, 1.0);
        let Some(quick) = &mut self.quick else { return };
        match level {
            Level::Brightness => {
                quick.brightness = fraction;
                quick.auto_brightness = false;
            }
            Level::Volume(stream) => {
                if let Some(volume) = quick.volumes.iter_mut().find(|v| v.stream == stream) {
                    volume.level = (fraction * volume.max as f32).round() as u32;
                }
            }
        }
        self.changed_at = Some(Instant::now());
        self.pending.retain(|(l, _)| *l != level);
        self.pending.push((level, fraction));
        cx.notify();
        if !self.sending.insert(level) {
            return;
        }
        cx.spawn(async move |this, cx| loop {
            let next = this.update(cx, |this, _| {
                let i = this.pending.iter().position(|(l, _)| *l == level);
                let value = i.map(|i| this.pending.remove(i).1);
                if value.is_none() {
                    this.sending.remove(&level);
                }
                let max = this.quick.as_ref().and_then(|q| q.volumes.iter().find(|v| Level::Volume(v.stream) == level)).map_or(0, |v| v.max);
                value.map(|v| (this.core.clone(), this.serial.clone(), v, max))
            });
            let Ok(Some((core, serial, value, max))) = next else { break };
            cx.background_executor()
                .spawn(async move {
                    let _ = match level {
                        Level::Brightness => core.set_brightness(serial, value),
                        Level::Volume(stream) => core.set_volume(serial, stream, (value * max as f32).round() as u32),
                    };
                })
                .await;
        })
        .detach();
    }

    /// Changes a quick setting locally at once and on the phone in the background.
    fn set(&mut self, change: impl FnOnce(&mut QuickSettings), work: impl FnOnce(&Core, String) + Send + 'static, cx: &mut Context<Self>) {
        if let Some(quick) = &mut self.quick {
            change(quick);
        }
        self.changed_at = Some(Instant::now());
        cx.notify();
        self.run(work, cx);
    }

    pub fn set_screen_timeout(&mut self, seconds: u32, cx: &mut Context<Self>) {
        self.set(|q| q.screen_timeout_seconds = seconds, move |core, serial| drop(core.set_screen_timeout(serial, seconds)), cx);
    }

    pub fn set_font_scale(&mut self, scale: f32, cx: &mut Context<Self>) {
        self.set(|q| q.font_scale = scale, move |core, serial| drop(core.set_font_scale(serial, scale)), cx);
    }

    pub fn set_animation_scale(&mut self, scale: f32, cx: &mut Context<Self>) {
        self.set(|q| q.animation_scale = scale, move |core, serial| drop(core.set_animation_scale(serial, scale)), cx);
    }

    /// Where what's playing is now, moved on since it was read.
    pub fn position_ms(&self) -> Option<u64> {
        let playing = self.playing.as_ref()?;
        let position = playing.position_ms?;
        let moved = if playing.playing { self.playing_at.elapsed().as_millis() as u64 } else { 0 };
        Some(match playing.duration_ms {
            Some(duration) => (position + moved).min(duration),
            None => position + moved,
        })
    }

    pub fn media(&mut self, action: MediaAction, cx: &mut Context<Self>) {
        if action == MediaAction::PlayPause {
            // Keep the position where it is now, then flip.
            let now = self.position_ms();
            if let Some(playing) = &mut self.playing {
                playing.position_ms = now;
                playing.playing = !playing.playing;
            }
            self.playing_at = Instant::now();
        }
        cx.notify();
        self.run(move |core, serial| drop(core.media_action(serial, action)), cx);
        self.refresh_soon(cx);
    }

    pub fn seek(&mut self, fraction: f32, cx: &mut Context<Self>) {
        let Some(playing) = &mut self.playing else { return };
        let Some(duration) = playing.duration_ms else { return };
        let position = (fraction.clamp(0.0, 1.0) * duration as f32) as u64;
        playing.position_ms = Some(position);
        self.playing_at = Instant::now();
        cx.notify();
        self.run(move |core, serial| drop(core.media_seek(serial, position)), cx);
    }

    /// Clears a notification (with Tether Buddy), hiding it at once.
    pub fn dismiss(&mut self, key: String, cx: &mut Context<Self>) {
        self.notifications.retain(|n| n.key != key);
        cx.notify();
        self.run(move |core, serial| drop(core.dismiss_notification(serial, key)), cx);
    }

    pub fn action(&mut self, key: String, index: u32, reply: Option<String>, cx: &mut Context<Self>) {
        let (core, serial) = (self.core.clone(), self.serial.clone());
        cx.spawn(async move |this, cx| {
            cx.background_executor().spawn(async move { core.notification_action(serial, key, index, reply) }).await.ok();
            let _ = this.update(cx, |this, cx| this.refresh_soon(cx));
        })
        .detach();
    }

    pub fn install_buddy(&mut self, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let (core, serial) = (self.core.clone(), self.serial.clone());
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { core.install_buddy(serial.clone()).and_then(|_| core.buddy_state(serial)) }).await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(state) = &result {
                    this.buddy = Some(*state);
                }
                cx.notify();
            });
            result.map(|_| ()).map_err(|e| e.to_string())
        })
    }
}
