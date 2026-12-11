// Small shared state read by the console, HTTP handlers and the display.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU8, Ordering::Relaxed};
use std::sync::Mutex;

use crate::modes::Mode;

static MODE: AtomicU8 = AtomicU8::new(0);
static IP: Mutex<String> = Mutex::new(String::new());
pub static RANGE_CHECK: AtomicBool = AtomicBool::new(false);
// -1 = no update running, else 0..=100 %
pub static OTA_PCT: AtomicI32 = AtomicI32::new(-1);
// Settings writes to flash since boot. One can freeze the packet timer for up to ~25 ms
pub static FLASH_SAVES: AtomicU32 = AtomicU32::new(0);


pub fn set_mode(m: Mode) {
	MODE.store(m as u8, Relaxed);
}


pub fn mode() -> Mode {
	Mode::from_i32(i32::from(MODE.load(Relaxed))).unwrap_or(Mode::Fly)
}


pub fn set_ip(ip: &str) {
	*IP.lock().unwrap() = ip.to_string();
}


pub fn ip() -> String {
	let ip = IP.lock().unwrap().clone();
	if ip.is_empty() { "-".into() } else { ip }
}
