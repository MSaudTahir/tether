//! Counts decoded frames from the first phone for a few seconds (no input is sent).
//! `cargo run --features client --example client_probe -- <data dir> [software]`
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tether_core::client::{Event, Options, Picture};

fn main() {
    let mut args = std::env::args().skip(1);
    let core = tether_core::Core::new(args.next().expect("data dir"));
    let software = args.next().as_deref() == Some("software");
    let device = core.devices().unwrap().into_iter().find(|d| d.state == "device").expect("no phone");
    let (gpu, rgba) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
    let options = Options { max_size: 0, software, ..Default::default() };
    let start = Instant::now();
    let client = {
        #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
        let (gpu, rgba) = (gpu.clone(), rgba.clone());
        core.start_client(&device.serial, &options, move |event| match event {
            #[cfg(target_os = "macos")]
            Event::Frame(Picture::Gpu(_)) => drop(gpu.fetch_add(1, Ordering::Relaxed)),
            Event::Frame(Picture::Rgba(_)) => drop(rgba.fetch_add(1, Ordering::Relaxed)),
            Event::Closed(reason) => eprintln!("closed: {reason:?}"),
        })
        .unwrap()
    };
    println!("connected in {:?}", start.elapsed());
    std::thread::sleep(Duration::from_secs(5));
    println!("size {:?}: {} GPU frames, {} RGBA frames in 5 s", client.size(), gpu.load(Ordering::Relaxed), rgba.load(Ordering::Relaxed));
}
