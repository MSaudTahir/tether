//! The phone's sound on the computer: samples from the core's audio connection, played on the
//! computer's default output. While it plays, the phone itself is quiet.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use tether_core::{client::AUDIO_RATE, Core};

/// Plays while it lives.
pub struct PhoneAudio {
    stop: Arc<AtomicBool>,
}

/// Samples waiting to be played (stereo, interleaved), kept short so sound stays in step.
type Queue = Arc<Mutex<VecDeque<f32>>>;
const MAX_QUEUED: usize = AUDIO_RATE as usize / 5 * 2;

impl PhoneAudio {
    /// Starts the phone's sound. `on_end` runs (on a background thread) if it stops by itself,
    /// with the reason.
    pub fn start(core: Arc<Core>, serial: String, on_end: impl FnOnce(String) + Send + 'static) -> Result<PhoneAudio, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let thread_stop = stop.clone();
        // cpal's stream stays on the thread that made it.
        thread::spawn(move || {
            let queue: Queue = Arc::new(Mutex::new(VecDeque::new()));
            let ended = Arc::new(Mutex::new(None::<String>));
            let stream = match output(queue.clone()) {
                Ok(stream) => stream,
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            };
            let connection = {
                let (queue, ended) = (queue.clone(), ended.clone());
                core.start_audio(&serial, move |samples| match samples {
                    Some(samples) => {
                        let mut queue = queue.lock().unwrap();
                        queue.extend(samples.iter().map(|&s| s as f32 / 32768.0));
                        // Drop the oldest if it fell behind (e.g. the computer was busy).
                        let over = queue.len().saturating_sub(MAX_QUEUED);
                        queue.drain(..over & !1);
                    }
                    None => *ended.lock().unwrap() = Some("The phone's sound stopped".into()),
                })
            };
            let connection = match connection {
                Ok(c) => c,
                Err(e) => {
                    let _ = ready_tx.send(Err(e.to_string()));
                    return;
                }
            };
            let _ = ready_tx.send(Ok(()));
            while !thread_stop.load(Ordering::Relaxed) {
                if let Some(reason) = ended.lock().unwrap().take() {
                    drop(connection);
                    drop(stream);
                    on_end(reason);
                    return;
                }
                thread::sleep(Duration::from_millis(200));
            }
            drop(connection);
            drop(stream);
        });
        match ready_rx.recv_timeout(Duration::from_secs(20)) {
            Ok(Ok(())) => Ok(PhoneAudio { stop }),
            Ok(Err(e)) => Err(e),
            Err(_) => {
                stop.store(true, Ordering::Relaxed);
                Err("The phone's sound didn't start".into())
            }
        }
    }
}

impl Drop for PhoneAudio {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// The computer's default output, fed from `queue` (48 kHz stereo), resampled to the device's rate.
fn output(queue: Queue) -> Result<cpal::Stream, String> {
    let device = cpal::default_host().default_output_device().ok_or("This computer has no sound output")?;
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let config = supported.config();
    let channels = config.channels as usize;
    let step = AUDIO_RATE as f64 / config.sample_rate as f64;
    let mut position = 0.0f64;
    let mut current = [0.0f32; 2];
    let mut next = [0.0f32; 2];
    let stream = device
        .build_output_stream::<f32, _, _>(
            config,
            move |data, _| {
                let mut queue = queue.lock().unwrap();
                for frame in data.chunks_mut(channels) {
                    // Step through the phone's samples at its rate, blending between neighbours.
                    position += step;
                    while position >= 1.0 {
                        position -= 1.0;
                        current = next;
                        next = match (queue.pop_front(), queue.pop_front()) {
                            (Some(l), Some(r)) => [l, r],
                            _ => [0.0, 0.0],
                        };
                    }
                    let t = position as f32;
                    let (l, r) = (current[0] + (next[0] - current[0]) * t, current[1] + (next[1] - current[1]) * t);
                    match frame {
                        [mono] => *mono = (l + r) / 2.0,
                        [left, right, rest @ ..] => {
                            *left = l;
                            *right = r;
                            rest.fill(0.0);
                        }
                        [] => {}
                    }
                }
            },
            |_| {},
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}
