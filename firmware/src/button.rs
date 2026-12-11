// The stock bind button as an input. It shares the PPM net with the main MCU and pulls it LOW while
// pressed, so PPM stops: pressed = line LOW and no frame for BUTTON_MIN_MS. (Held at power-on it
// puts the stock MCU in its own bind mode, which sends no PPM until the next power cycle.)
//
// Presses less than BUTTON_GAP_MS apart form one burst, decided once the gap has passed:
//   1 press       -> Gesture::Single (the model's Source::Button: toggle / cycle / pulse)
//   BIND_PRESSES+ -> Gesture::Bind (main.rs arms a bind, one more press confirms it)
//   anything else -> ignored (reported, so a miscount shows on the OLED)

use std::sync::Mutex;

use serde_json::json;

use crate::config::*;
use crate::{ppm, ppmwatch};


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
	Single,
	Bind,
}


struct State {
	seen: u32,     // ppm::button_presses() already counted
	count: u32,    // presses in this burst
	last_up: u32,  // ms of the last release
	pending: Option<Gesture>,
}


static STATE: Mutex<State> = Mutex::new(State { seen: 0, count: 0, last_up: 0, pending: None });


fn now_ms() -> u32 {
	(unsafe { esp_idf_svc::sys::esp_timer_get_time() } / 1000) as u32
}


// A burst is in progress (ppmwatch keeps its own PPM events quiet meanwhile, they'd only be noise).
pub fn busy() -> bool {
	ppm::button_down() || STATE.lock().unwrap().count > 0
}


fn oled(a: &str, b: String) -> [String; 4] {
	["BUTTON".into(), a.into(), b, String::new()]
}


// Call every main-loop pass (~5 ms). Presses are detected and counted in ppm::button_held(),
// which this also samples (in FLY the radio timer samples it every packet as well).
pub fn poll() {
	ppm::button_held();
	let now = now_ms();
	let mut s = STATE.lock().unwrap();
	let total = ppm::button_presses();
	let new = total.wrapping_sub(s.seen);
	if new > 0 {
		s.seen = total;
		s.count += new;
		s.last_up = ppm::button_release_ms();
		let n = s.count;
		drop(s);
		log::info!("button press {n}");
		let txt = if n >= BIND_PRESSES { "BIND".to_string() } else { format!("{n}/{BIND_PRESSES} bind") };
		ppmwatch::show(oled(&format!("press {n}"), txt));
		return;
	}
	if ppm::button_aborted() {
		log::warn!("PPM LOW for {BUTTON_HOLD_MAX_MS} ms: not a button press, signal lost");
	}
	// Not while a press is down or may be starting (line LOW, not yet qualified; a separator only
	// delays the decision by one pass)
	let gap_over = (now.wrapping_sub(s.last_up) as i32) >= BUTTON_GAP_MS as i32;
	// (and re-read the counter: the radio timer may have counted a release since the top)
	if s.count > 0 && gap_over && !ppm::button_down() && !ppm::button_pending() && ppm::button_presses() == s.seen {
		let n = std::mem::take(&mut s.count);
		let g = match n {
			1 => Some(Gesture::Single),
			n if n >= BIND_PRESSES => Some(Gesture::Bind),
			_ => None,
		};
		s.pending = g;
		drop(s);
		let name = match g {
			Some(Gesture::Single) => "single",
			Some(Gesture::Bind) => "bind",
			None => "ignored",
		};
		ppmwatch::note(json!({"t": "ppm_evt", "kind": "button", "presses": n, "gesture": name, "ms": now}),
			oled(name, format!("{n} press{}", if n == 1 { "" } else { "es" })));
	}
}


// The last finished burst, once.
pub fn take() -> Option<Gesture> {
	STATE.lock().unwrap().pending.take()
}
