//! Plays nothing: starts the phone's audio connection for a few seconds and counts samples.
//!     TETHER_DATA=<data folder> cargo run --features client --example audio_probe -- <serial>
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

fn main() {
    let data = std::env::var("TETHER_DATA").expect("TETHER_DATA");
    let serial = std::env::args().nth(1).expect("serial");
    let core = tether_core::Core::new(data);
    let count = Arc::new(AtomicUsize::new(0));
    let counter = count.clone();
    let audio = core.start_audio(&serial, move |samples| match samples {
        Some(s) => {
            counter.fetch_add(s.len(), Ordering::Relaxed);
        }
        None => eprintln!("ended"),
    });
    match audio {
        Ok(_audio) => {
            std::thread::sleep(std::time::Duration::from_secs(3));
            println!("{} samples in 3 s", count.load(Ordering::Relaxed));
        }
        Err(e) => println!("error: {e}"),
    }
}
