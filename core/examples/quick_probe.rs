//! Prints the phone's quick settings and what's playing (read-only): cargo run --example quick_probe -- SERIAL
fn main() {
    let dir = std::env::var("TETHER_DATA").expect("TETHER_DATA");
    let core = tether_core::Core::new(dir);
    let serial = std::env::args().nth(1).expect("serial");
    println!("{:#?}", core.quick_settings(serial.clone()));
    println!("{:#?}", core.now_playing(serial.clone()));
    println!("{:?}", core.buddy_state(serial));
}
