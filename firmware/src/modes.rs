// Boot-mode selection: a one-shot request in NVS (console, OTA or the app), else a held
// power-on stick combo, else FLY.

use std::time::{Duration, Instant};

use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault};

use crate::config::*;
use crate::display::Display;
use crate::ppm;


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
	Fly = 0,
	Sim = 1,
	Config = 2,
}


impl Mode {
	pub fn name(self) -> &'static str {
		match self {
			Mode::Fly => "FLY",
			Mode::Sim => "SIM",
			Mode::Config => "CONFIG",
		}
	}


	pub fn from_i32(v: i32) -> Option<Self> {
		[Mode::Fly, Mode::Sim, Mode::Config].into_iter().find(|m| *m as i32 == v)
	}


	// "fly" / "sim" / "config", as used by the app and the HTTP endpoints
	pub fn from_name(s: &str) -> Option<Self> {
		[Mode::Fly, Mode::Sim, Mode::Config].into_iter().find(|m| m.name().eq_ignore_ascii_case(s))
	}
}


// -1 / +1 at either end of travel, 0 otherwise
fn end(v: u16) -> i8 {
	i8::from(v > COMBO_HI) - i8::from(v < COMBO_LO)
}


fn combo_now(c: &[u16; PPM_MAX_CH], n: usize) -> Option<Mode> {
	if n < 4 || end(c[CH_THR]) != -1 || end(c[CH_ELE]) == 0 {
		return None;
	}
	match (end(c[CH_RUD]), end(c[CH_AIL])) {
		(0, _) | (_, 0) => None,
		(r, a) if r != a => Some(Mode::Config),
		_ => Some(Mode::Sim),
	}
}


fn combo_live(c: &mut [u16; PPM_MAX_CH]) -> Option<Mode> {
	let n = ppm::read(c);
	if !ppm::fresh() {
		return None; // stale frame: not a held combo
	}
	combo_now(c, n)
}


// Store a one-shot request and reboot into it.
pub fn reboot_into(nvs: &EspDefaultNvsPartition, m: Mode) -> ! {
	if let Ok(s) = EspNvs::<NvsDefault>::new(nvs.clone(), "tx", true) {
		let _ = s.set_i32("next_mode", m as i32);
	}
	std::thread::sleep(Duration::from_millis(50));
	esp_idf_svc::hal::reset::restart();
}


pub fn select_at_boot(nvs: &EspDefaultNvsPartition, disp: &mut Display) -> Mode {
	if let Ok(s) = EspNvs::<NvsDefault>::new(nvs.clone(), "tx", true) {
		if let Ok(Some(v)) = s.get_i32("next_mode") {
			let _ = s.remove("next_mode"); // one-shot
			if let Some(m) = Mode::from_i32(v) {
				return m;
			}
		}
	}

	// The stock MCU starts up (beeps, throttle check) before its PPM appears.
	let t0 = Instant::now();
	while !ppm::fresh() && t0.elapsed() < Duration::from_millis(PPM_BOOT_WAIT_MS as u64) {
		disp.show(&["FS-i4 TX", "wait sticks"]);
		std::thread::sleep(Duration::from_millis(50));
	}
	let mut c = [0u16; PPM_MAX_CH];
	if !ppm::fresh() {
		log::warn!("no stick PPM after {PPM_BOOT_WAIT_MS} ms -> FLY");
		return Mode::Fly;
	}

	// Combo window: a combo may be entered (or already held) during the first seconds.
	let w0 = Instant::now();
	let want = loop {
		if let Some(m) = combo_live(&mut c) {
			break m;
		}
		let n = ppm::read(&mut c);
		let left = COMBO_WINDOW_MS.saturating_sub(w0.elapsed().as_millis() as u32);
		if left == 0 {
			log::info!("no combo, sticks (ail ele thr rud) = {:?} -> FLY", &c[..n.min(4)]);
			return Mode::Fly;
		}
		disp.show(&["FS-i4 TX", "hold combo", &format!("{}.{}s", left / 1000, left % 1000 / 100)]);
		std::thread::sleep(Duration::from_millis(50));
	};
	log::info!("combo {} with sticks (ail ele thr rud) = {:?}", want.name(), &c[..4]);

	let held = Instant::now();
	loop {
		if combo_live(&mut c) != Some(want) {
			return Mode::Fly; // released early -> normal boot
		}
		let h = held.elapsed().as_millis() as u32;
		if h >= COMBO_HOLD_MS {
			break;
		}
		let l2 = format!("-> {}", want.name());
		let l3 = format!("hold {}", (COMBO_HOLD_MS - h) / 100);
		disp.show(&["COMBO", &l2, &l3]);
		std::thread::sleep(Duration::from_millis(50));
	}
	// Wait for release so the combo doesn't leak into the new mode (gives up if PPM goes quiet)
	disp.show(&[want.name(), "release", "sticks"]);
	let r0 = Instant::now();
	while ppm::fresh() && combo_live(&mut c) == Some(want) && r0.elapsed() < Duration::from_secs(3) {
		std::thread::sleep(Duration::from_millis(20));
	}
	if !ppm::fresh() {
		log::warn!("stick PPM stopped while the combo was held");
	}
	want
}
