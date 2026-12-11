// Bind-button test: does the stock MCU signal anything on its PPM output (or on a jumpered pin)?
// The PPM RX ISR hands every raw frame here BEFORE ppm.rs filters it, so frames the decoder
// would drop (extra channels, odd separators, out-of-range pulses) are still seen.
//
// Events (each one: log line, OLED for 3 s, `{"t":"ppm_evt",...}` to the app, kept since boot):
//   first : first PPM frame after power-on (its time shows how long the stock MCU took)
//   shape : channel count, separator width, line polarity or out-of-range pulses changed
//   gap   : PPM came back after a pause (gap_ms = how long it was missing)
//   lost  : no PPM frame for LOST_MS
//   pin   : a watched spare GPIO changed level (jumper test, internal pull-up: LOW = pulled down)
// Ask for everything with {"cmd":"ppm_watch"} (app), `ppm` (USB console) or GET /ppm (CONFIG).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering::*};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use esp_idf_svc::sys;
use serde_json::{json, Value};

// Free pins on the ESP32-C3 board, read with the internal pull-up. GPIO9 is the board's BOOT
// button: pressing it is a free self-test of the pin watch.
pub const WATCH_PINS: [i32; 4] = [2, 7, 9, 10];
const PIN_DEBOUNCE_MS: u32 = 20;
// A separator differing by less than this from the previous frame's is the same shape
const SEP_TOL_US: u32 = 40;
// Pulses outside this are flagged (sticks give ~1000..2000)
const CH_MIN_US: u32 = 900;
const CH_MAX_US: u32 = 2100;
const GAP_MS: u32 = 60; // the stock frame is ~18 ms
const LOST_MS: u32 = 150;
const RAW_MAX_CH: usize = 12;
const HISTORY: usize = 48;
const OVERLAY_MS: u64 = 3000;

const K_FIRST: u32 = 1;
const K_SHAPE: u32 = 2;
const K_GAP: u32 = 3;

// --- ISR side: lock-free ring of raw frame records ---
// words: 0 t_ms | 1 kind | n_raw<<8 | first_hi<<16 | oor<<17 | 2 sep_min | sep_max<<16
//        3 period_us | 4..10 channel pairs (lo | hi<<16)
const WORDS: usize = 10;
const RING: usize = 32;
static RING_BUF: [[AtomicU32; WORDS]; RING] = [const { [const { AtomicU32::new(0) }; WORDS] }; RING];
static HEAD: AtomicU32 = AtomicU32::new(0);
// last frame (for the shape comparison and the live snapshot)
static LAST: [AtomicU32; WORDS] = [const { AtomicU32::new(0) }; WORDS];
static LAST_US: AtomicU32 = AtomicU32::new(0); // ISR time of the last frame
static PER_MIN: AtomicU32 = AtomicU32::new(u32::MAX);
static PER_MAX: AtomicU32 = AtomicU32::new(0);
static RAW_FRAMES: AtomicU32 = AtomicU32::new(0);


struct Raw {
	n: usize,
	first_hi: bool,
	oor: bool,
	sep_min: u32,
	sep_max: u32,
	ch: [u16; RAW_MAX_CH],
}


fn decode(syms: &[sys::rmt_symbol_word_t]) -> Raw {
	let mut r = Raw { n: 0, first_hi: false, oor: false, sep_min: u32::MAX, sep_max: 0, ch: [0; RAW_MAX_CH] };
	for (i, s) in syms.iter().enumerate() {
		let w = unsafe { s.val };
		let (d0, l0, d1) = (w & 0x7FFF, (w >> 15) & 1, (w >> 16) & 0x7FFF);
		if i == 0 {
			r.first_hi = l0 != 0;
		}
		// the separator is the LOW part (whatever the polarity turns out to be, take part 0)
		if d0 > 0 {
			r.sep_min = r.sep_min.min(d0);
			r.sep_max = r.sep_max.max(d0);
		}
		if d0 == 0 || d1 == 0 {
			break; // end of frame (idle timeout)
		}
		let iv = d0 + d1;
		r.oor |= !(CH_MIN_US..=CH_MAX_US).contains(&iv);
		if r.n < RAW_MAX_CH {
			r.ch[r.n] = iv.min(u32::from(u16::MAX)) as u16;
		}
		r.n += 1;
	}
	if r.sep_min == u32::MAX {
		r.sep_min = 0;
	}
	r
}


// Called from ppm.rs's RMT RX ISR with every frame, before any filtering.
pub fn isr_frame(syms: &[sys::rmt_symbol_word_t]) {
	let now_us = unsafe { sys::esp_timer_get_time() } as u32;
	let r = decode(syms);
	let prev_us = LAST_US.swap(now_us | 1, Relaxed);
	let period = if prev_us == 0 { 0 } else { now_us.wrapping_sub(prev_us) };
	let frames = RAW_FRAMES.fetch_add(1, Relaxed);

	let w1 = (r.n.min(255) as u32) << 8 | u32::from(r.first_hi) << 16 | u32::from(r.oor) << 17;
	let w2 = r.sep_min.min(0xFFFF) | r.sep_max.min(0xFFFF) << 16;
	let old1 = LAST[1].load(Relaxed) & !0xFF;
	let old2 = LAST[2].load(Relaxed);
	let (osmin, osmax) = (old2 & 0xFFFF, old2 >> 16);

	let kind = if frames == 0 {
		K_FIRST
	} else if period > GAP_MS * 1000 {
		K_GAP
	} else if w1 != old1 || r.sep_min.abs_diff(osmin) > SEP_TOL_US || r.sep_max.abs_diff(osmax) > SEP_TOL_US {
		K_SHAPE
	} else {
		0
	};

	let mut words = [0u32; WORDS];
	// ms from the 64-bit clock: now_us is truncated to u32 and wraps every ~71.6 min
	words[0] = (unsafe { sys::esp_timer_get_time() } / 1000) as u32;
	words[1] = w1 | kind;
	words[2] = w2;
	words[3] = period;
	for (i, p) in r.ch.chunks(2).enumerate() {
		words[4 + i] = u32::from(p[0]) | u32::from(p[1]) << 16;
	}
	for (d, s) in LAST.iter().zip(words) {
		d.store(s, Relaxed);
	}
	if frames > 0 && kind != K_GAP {
		PER_MIN.fetch_min(period, Relaxed);
		PER_MAX.fetch_max(period, Relaxed);
	}
	if kind != 0 {
		let h = HEAD.load(Relaxed);
		for (d, s) in RING_BUF[h as usize % RING].iter().zip(words) {
			d.store(s, Relaxed);
		}
		HEAD.store(h.wrapping_add(1), Release);
	}
}


fn frame_json(w: &[u32; WORDS]) -> Value {
	let n = ((w[1] >> 8) & 0xFF) as usize;
	let ch: Vec<u32> = (0..n.min(RAW_MAX_CH)).map(|i| (w[4 + i / 2] >> (16 * (i % 2))) & 0xFFFF).collect();
	json!({
		"ms": w[0],
		"n": n,
		"sep": [w[2] & 0xFFFF, w[2] >> 16],
		"period_us": w[3],
		"first_hi": (w[1] >> 16) & 1 == 1,
		"oor": (w[1] >> 17) & 1 == 1,
		"ch": ch,
	})
}


// --- task side ---
struct State {
	tail: u32,
	dropped: u32,
	lost: bool,
	pins: Vec<(i32, i32, i32, Instant)>, // gpio, reported level, candidate level, candidate since
	history: VecDeque<Value>,
	unsent: VecDeque<Value>,
	overlay: Option<(Instant, [String; 4])>,
}


static STATE: Mutex<Option<State>> = Mutex::new(None);


fn now_ms() -> u32 {
	(unsafe { sys::esp_timer_get_time() } / 1000) as u32
}


// Sets up the pin watch. Call once at boot (ppm::begin already feeds the ISR side).
pub fn begin() {
	let mut pins = Vec::new();
	for g in WATCH_PINS {
		unsafe {
			let ok = sys::gpio_reset_pin(g) == 0
				&& sys::gpio_set_direction(g, sys::gpio_mode_t_GPIO_MODE_INPUT) == 0
				&& sys::gpio_pullup_en(g) == 0;
			if ok {
				std::thread::sleep(Duration::from_millis(1));
				let l = sys::gpio_get_level(g);
				pins.push((g, l, l, Instant::now()));
			}
		}
	}
	let levels: Vec<String> = pins.iter().map(|p| format!("{}={}", p.0, p.1)).collect();
	log::info!("ppmwatch: pins {} (pull-up, LOW = pulled down)", levels.join(" "));
	*STATE.lock().unwrap() = Some(State {
		tail: 0,
		dropped: 0,
		lost: false,
		pins,
		history: VecDeque::new(),
		unsent: VecDeque::new(),
		overlay: None,
	});
}


// OLED lines for OVERLAY_MS, without an event.
pub fn show(oled: [String; 4]) {
	if let Some(s) = STATE.lock().unwrap().as_mut() {
		s.overlay = Some((Instant::now(), oled));
	}
}


// An event from elsewhere (the button): log, app, OLED.
pub fn note(ev: Value, oled: [String; 4]) {
	if let Some(s) = STATE.lock().unwrap().as_mut() {
		push(s, ev, oled);
	}
}


fn push(s: &mut State, ev: Value, oled: [String; 4]) {
	log::info!("ppm_evt {ev}");
	if s.history.len() == HISTORY {
		s.history.pop_front();
	}
	s.history.push_back(ev.clone());
	if s.unsent.len() == HISTORY {
		s.unsent.pop_front();
	}
	s.unsent.push_back(ev);
	s.overlay = Some((Instant::now(), oled));
}


fn ch_line(ch: &[u32], from: usize) -> String {
	ch.iter().skip(from).take(2).map(|c| c.to_string()).collect::<Vec<_>>().join(" ")
}


// Every main-loop pass: turns ISR records into events, watches pins and PPM loss.
pub fn poll() {
	// During a button burst every press cuts PPM: those gaps are expected, keep the OLED on the count
	let quiet = crate::button::busy();
	const HOLD_MS: u32 = 80;
	let mut g = STATE.lock().unwrap();
	let Some(s) = g.as_mut() else { return };

	let head = HEAD.load(Acquire);
	if head.wrapping_sub(s.tail) > RING as u32 {
		s.dropped += head.wrapping_sub(s.tail) - RING as u32;
		s.tail = head.wrapping_sub(RING as u32);
	}
	while s.tail != head {
		let w: [u32; WORDS] = std::array::from_fn(|i| RING_BUF[s.tail as usize % RING][i].load(Relaxed));
		// Held back HOLD_MS: the frame a button press cuts arrives before the press qualifies (40 ms+),
		// by then busy() says it was the button and the event is dropped
		if now_ms().wrapping_sub(w[0]) < HOLD_MS {
			break;
		}
		s.tail = s.tail.wrapping_add(1);
		let mut ev = frame_json(&w);
		let kind = w[1] & 0xFF;
		ev["t"] = "ppm_evt".into();
		ev["kind"] = match kind {
			K_FIRST => "first",
			K_GAP => "gap",
			_ => "shape",
		}
		.into();
		if kind == K_GAP {
			ev["gap_ms"] = (w[3] / 1000).into();
		}
		if s.dropped > 0 {
			ev["dropped_before"] = s.dropped.into();
			s.dropped = 0;
		}
		let ch: Vec<u32> = ev["ch"].as_array().map(|a| a.iter().filter_map(|v| v.as_u64()).map(|v| v as u32).collect()).unwrap_or_default();
		let title = match kind {
			K_FIRST => format!("PPM 1st {}s", w[0] / 1000),
			K_GAP => format!("PPM GAP{}", w[3] / 1000),
			_ => "PPM SHAPE".into(),
		};
		let oled = [
			title,
			format!("n{} s{}-{}{}", ev["n"], w[2] & 0xFFFF, w[2] >> 16, if (w[1] >> 17) & 1 == 1 { "!" } else { "" }),
			ch_line(&ch, 0),
			ch_line(&ch, 2),
		];
		s.lost = false;
		if !quiet {
			push(s, ev, oled);
		}
	}

	// PPM loss (no frame for LOST_MS); the comeback is reported as a gap by the ISR
	let last = LAST_US.load(Relaxed);
	let since = (unsafe { sys::esp_timer_get_time() } as u32).wrapping_sub(last) / 1000;
	if last != 0 && !s.lost && since > LOST_MS {
		// during a button burst a gap is expected; if PPM is still gone afterwards, report it then
		if !quiet {
			s.lost = true;
			let ev = json!({"t": "ppm_evt", "kind": "lost", "ms": now_ms(), "after_frames": RAW_FRAMES.load(Relaxed)});
			push(s, ev, ["PPM LOST".into(), String::new(), String::new(), String::new()]);
		}
	}

	// Spare pins, debounced
	let mut changed = Vec::new();
	for p in s.pins.iter_mut() {
		let l = unsafe { sys::gpio_get_level(p.0) };
		if l != p.2 {
			p.2 = l;
			p.3 = Instant::now();
		} else if l != p.1 && p.3.elapsed() >= Duration::from_millis(PIN_DEBOUNCE_MS.into()) {
			p.1 = l;
			changed.push((p.0, l));
		}
	}
	for (gpio, level) in changed {
		let ev = json!({"t": "ppm_evt", "kind": "pin", "ms": now_ms(), "gpio": gpio, "level": level});
		let txt = format!("GPIO{gpio} {}", if level == 0 { "LOW" } else { "HIGH" });
		push(s, ev, ["PIN".into(), txt, String::new(), String::new()]);
	}
}


// OLED lines for the last event, for OVERLAY_MS after it.
pub fn overlay() -> Option<[String; 4]> {
	let g = STATE.lock().unwrap();
	let (t, l) = g.as_ref()?.overlay.as_ref()?;
	(t.elapsed() < Duration::from_millis(OVERLAY_MS)).then(|| l.clone())
}


// Next event not yet sent to the app.
pub fn take_unsent() -> Option<Value> {
	STATE.lock().unwrap().as_mut()?.unsent.pop_front()
}


// Live raw frame, period range since the last call, pin levels and every event since boot.
pub fn report() -> Value {
	let w: [u32; WORDS] = std::array::from_fn(|i| LAST[i].load(Relaxed));
	let (pmin, pmax) = (PER_MIN.swap(u32::MAX, Relaxed), PER_MAX.swap(0, Relaxed));
	let g = STATE.lock().unwrap();
	let (events, pins): (Vec<Value>, Vec<Value>) = match g.as_ref() {
		Some(s) => (s.history.iter().cloned().collect(), s.pins.iter().map(|p| json!([p.0, p.1])).collect()),
		None => (Vec::new(), Vec::new()),
	};
	json!({
		"t": "ppm_watch",
		"frames": RAW_FRAMES.load(Relaxed),
		"now": frame_json(&w),
		"period_us": [if pmin == u32::MAX { 0 } else { pmin }, pmax],
		"pins": pins,
		"events": events,
	})
}
