// Stick -> servo pipeline, run for every radio packet (3850 us) inside the packet timer.
// Integer maths only (the ESP32-C3 has no FPU).
//
//   calibrate -> flight mode -> rates/expo -> trims -> throttle curve
//   -> wing/tail mixing (+ ail->rud, flap->ele, differential) -> free mixes
//   -> channel assignment -> reverse / endpoints / sub-trim -> servo speed
//   -> throttle cut / power-on lock -> us

use std::sync::atomic::{AtomicU16, Ordering::Relaxed};
use std::sync::Mutex;

use crate::model::*;


pub struct Mixer {
	pub model: Model,
	pub cal: [Cal; 4],
	// Virtual switches (-1000 / 0 / +1000), set from the app. Conditions are active when > 0.
	pub aux: [i16; NUM_AUX],
	// Bind button (Source::Button): value for toggle/cycle, step index, end of a pulse (esp_timer
	// us; a deadline, so it also ends where the mixer isn't running). Read it with button_value()
	button: i16,
	button_step: usize,
	pulse_until_us: i64,
	logic: [i32; MAX_LOGIC],
	pre: [i32; NUM_OUT], // per-mille after mixing (Source::Out)
	pos: [i32; NUM_OUT], // last pulse per channel after servo speed, in 1/256 us so slow speeds keep their fraction
	pub fm: usize,
	pub cut_active: bool,
	pub sticks_pm: [i32; 4],
	// ail, ele, thr, rud after rates/expo/trims/throttle curve/cut, before any mixing (SIM gamepad)
	pub controls: [i32; 4],
}

static MIXER: Mutex<Option<Mixer>> = Mutex::new(None);
// Pulse on the first channel that carries the throttle (1000 if none does)
static THROTTLE_US: AtomicU16 = AtomicU16::new(1000);


impl Mixer {
	pub fn new(model: Model, cal: [Cal; 4]) -> Self {
		let button = button_start(&model.button);
		Self {
			model,
			cal,
			// centre (0) = CH5/CH6 at 1500 like stock; aux 2 (flight mode) starts at FM1
			aux: std::array::from_fn(|i| if i == 2 { -1000 } else { 0 }),
			logic: [-1000; MAX_LOGIC],
			button,
			button_step: 0,
			pulse_until_us: 0,
			pre: [0; NUM_OUT],
			pos: [1500 * 256; NUM_OUT],
			fm: 0,
			cut_active: false,
			sticks_pm: [0; 4],
			controls: [0, 0, -1000, 0],
		}
	}


	fn src(&self, s: Source) -> i32 {
		match s {
			Source::None => 0,
			Source::On => 1000,
			Source::Stick { n } => self.sticks_pm.get(n as usize).copied().unwrap_or(0),
			Source::Aux { n } => i32::from(self.aux.get(n as usize).copied().unwrap_or(0)),
			Source::Logic { n } => self.logic.get(n as usize).copied().unwrap_or(-1000),
			Source::Out { n } => self.pre.get(n as usize).copied().unwrap_or(0),
			Source::Button => i32::from(self.button_value()),
		}
	}


	// One single press of the bind button.
	pub fn button_press(&mut self) {
		match &self.model.button {
			ButtonMode::Toggle => self.button = if self.button > 0 { -1000 } else { 1000 },
			ButtonMode::Cycle { steps } => {
				self.button_step = (self.button_step + 1) % steps.len().max(1);
				self.button = steps.get(self.button_step).copied().unwrap_or(-1000);
			}
			ButtonMode::Pulse { ms } => self.pulse_until_us = now_us() + i64::from(*ms) * 1000,
		}
	}


	// Source::Button now.
	pub fn button_value(&self) -> i16 {
		match self.model.button {
			ButtonMode::Pulse { .. } if now_us() < self.pulse_until_us => 1000,
			ButtonMode::Pulse { .. } => -1000,
			_ => self.button,
		}
	}


	// A live edit of the active model keeps the button position unless its mode changed; another
	// model (switch or reset) always starts with the button at its first position.
	pub fn set_model(&mut self, model: Model, same_model: bool) {
		if !same_model || model.button != self.model.button {
			self.button_step = 0;
			self.pulse_until_us = 0;
			self.button = button_start(&model.button);
		}
		self.model = model;
	}


	// A condition: None counts as "always", anything else is active when > 0.
	fn active(&self, s: Source) -> bool {
		s == Source::None || self.src(s) > 0
	}


	// `sticks_us`: stock PPM ail, ele, thr, rud (None = stick signal lost).
	// `armed`: false holds the throttle at the cut value (power-on throttle lock).
	pub fn run(&mut self, sticks_us: Option<[u16; 4]>, armed: bool, dt_us: i32) -> [u16; NUM_OUT] {
		let m = &self.model;
		// 1. calibrate (signal lost: centred sticks, throttle low)
		self.sticks_pm = match sticks_us {
			Some(s) => std::array::from_fn(|i| calibrate(s[i], self.cal[i])),
			None => [0, 0, -1000, 0],
		};
		let [ail, ele, thr, rud] = self.sticks_pm;

		// 2. logical switches (may reference sticks, aux, other logic, last outputs)
		for i in 0..m.logic.len().min(MAX_LOGIC) {
			let l = &m.logic[i];
			let (a, b) = (self.src(l.a), self.src(l.b));
			let v = i32::from(l.value);
			let on = match l.op {
				LogicOp::Off => false,
				LogicOp::Gt => a > v,
				LogicOp::Lt => a < v,
				LogicOp::AbsGt => a.abs() > v,
				LogicOp::And => a > 0 && b > 0,
				LogicOp::Or => a > 0 || b > 0,
			};
			self.logic[i] = if on { 1000 } else { -1000 };
		}

		// 3. flight mode
		let n_fm = m.flight_modes.len().max(1);
		let sel = self.src(m.fm_source);
		let fm = if sel < -333 { 0 } else if sel <= 333 { 1 } else { 2 };
		self.fm = fm.min(n_fm - 1);
		let f = &m.flight_modes[self.fm];

		// 4. rates / expo / trims, throttle curve
		let a = expo_rate(ail, f.rates[0]) + i32::from(f.trims[0]);
		let e = expo_rate(ele, f.rates[1]) + i32::from(f.trims[1]);
		let r = expo_rate(rud, f.rates[2]) + i32::from(f.trims[3]);
		let t = curve5(thr, &m.throttle.curve) + i32::from(f.trims[2]);
		let flap = i32::from(f.flap);

		// 5. wing / tail mixing
		let diff = |x: i32| if x < 0 { x * (100 - i32::from(m.ail_diff).clamp(0, 100)) / 100 } else { x };
		let ele_t = e + flap * i32::from(m.flap_to_ele) / 100;
		let rud_t = r + a * i32::from(m.ail_to_rud) / 100;
		let mut out = [0i32; NUM_OUT];
		out[2] = t;
		match m.wing {
			Wing::Normal => out[0] = a,
			Wing::Flaperon => {
				out[0] = diff(a) + flap;
				out[4] = diff(-a) + flap; // second aileron (reverse its channel if needed)
			}
			Wing::Elevon => {
				out[0] = ele_t + diff(a);
				out[1] = ele_t + diff(-a);
				out[3] = rud_t;
			}
		}
		if m.wing != Wing::Elevon {
			match m.tail {
				Tail::Normal => {
					out[1] = ele_t;
					out[3] = rud_t;
				}
				Tail::VTail => {
					out[1] = ele_t + rud_t;
					out[3] = ele_t - rud_t;
				}
			}
		}

		// 6. free mixes
		for mx in m.mixes.iter().take(MAX_MIXES) {
			if !self.active(mx.when) {
				continue;
			}
			let mut v = self.src(mx.src);
			if let Some(c) = &mx.curve {
				v = curve5(v, c);
			}
			let d = usize::from(mx.dst).min(NUM_OUT - 1);
			out[d] += v * i32::from(mx.weight) / 100 + i32::from(mx.offset);
		}
		// clamped so a mix that feeds its own source can't run away
		self.pre = out.map(|v| v.clamp(-1500, 1500));

		// 7. channels: what each one carries, then reverse, endpoints, sub-trim, servo speed
		self.cut_active = m.throttle.cut != Source::None && self.src(m.throttle.cut) > 0;
		let hold_thr = self.cut_active || !armed;
		self.controls = [a, e, if hold_thr { -1000 } else { t }, r].map(|v| v.clamp(-1000, 1000));
		let mut res = [1500u16; NUM_OUT];
		for i in 0..NUM_OUT {
			let o = &m.outputs[i];
			let mut v = self.src(m.channels[i]).clamp(-1500, 1500);
			if o.reverse {
				v = -v;
			}
			v = if v >= 0 { v * i32::from(o.max) / 100 } else { v * i32::from(o.min) / 100 };
			let target = (1500 + v / 2 + i32::from(o.subtrim)).clamp(750, 2250) * 256;
			self.pos[i] = if hold_thr && m.channels[i].is_throttle() {
				i32::from(m.throttle.cut_us) * 256
			} else if o.speed_ms == 0 {
				target
			} else {
				// full 1000 us travel takes speed_ms
				let step = (256 * dt_us.clamp(0, 100_000) / i32::from(o.speed_ms)).max(1);
				self.pos[i] + (target - self.pos[i]).clamp(-step, step)
			};
			res[i] = (self.pos[i] / 256) as u16;
		}
		let thr_ch = m.channels.iter().position(|c| c.is_throttle());
		THROTTLE_US.store(thr_ch.map_or(1000, |i| res[i]), Relaxed);
		res
	}
}


// PPM us -> per-mille using the stick calibration.
pub fn calibrate(us: u16, c: Cal) -> i32 {
	let (us, ce) = (i32::from(us), i32::from(c.center));
	let v = if us >= ce {
		(us - ce) * 1000 / (i32::from(c.max) - ce).max(1)
	} else {
		(us - ce) * 1000 / (ce - i32::from(c.min)).max(1)
	};
	v.clamp(-1000, 1000)
}


// Expo (OpenTX-style cubic blend) then rate, x and result in per-mille. Positive expo is
// softer around centre, negative is the same curve mirrored (steeper around centre)
pub fn expo_rate(x: i32, r: Rate) -> i32 {
	let k = i64::from(r.expo.clamp(-100, 100));
	let x = i64::from(x.clamp(-1000, 1000));
	// u in 0..=1000 -> blend of linear and cubic, k in 0..=100
	let soft = |u: i64, k: i64| (u * (100 - k) + k * (u * u * u / 1_000_000)) / 100;
	let a = x.abs();
	let y = if k >= 0 { soft(a, k) } else { 1000 - soft(1000 - a, -k) };
	(x.signum() * y * i64::from(r.rate.clamp(0, 150)) / 100) as i32
}


// 5-point curve at -1000, -500, 0, 500, 1000.
pub fn curve5(x: i32, c: &[i16; 5]) -> i32 {
	let x = x.clamp(-1000, 1000);
	let seg = ((x + 1000) / 500).min(3) as usize;
	let x0 = seg as i32 * 500 - 1000;
	let (y0, y1) = (i32::from(c[seg]), i32::from(c[seg + 1]));
	y0 + (y1 - y0) * (x - x0) / 500
}

// Shared instance (used by the packet timer and the app link)


fn button_start(b: &ButtonMode) -> i16 {
	match b {
		ButtonMode::Cycle { steps } => steps.first().copied().unwrap_or(-1000),
		_ => -1000,
	}
}


fn now_us() -> i64 {
	unsafe { esp_idf_svc::sys::esp_timer_get_time() }
}


pub fn install(m: Mixer) {
	*MIXER.lock().unwrap() = Some(m);
}


// Called every packet and never blocks: if the app is updating the model right now the
// previous outputs are reused for this one packet (returns false)
pub fn compute(sticks_us: Option<[u16; 4]>, armed: bool, dt_us: i32, last: &mut [u16; NUM_OUT]) -> bool {
	match MIXER.try_lock() {
		Ok(mut g) => {
			if let Some(m) = g.as_mut() {
				*last = m.run(sticks_us, armed, dt_us);
			}
			true
		}
		Err(_) => false,
	}
}


// Run `f` on the shared mixer (app commands: change model, set aux, read state).
pub fn with<R>(f: impl FnOnce(&mut Mixer) -> R) -> Option<R> {
	MIXER.lock().ok()?.as_mut().map(f)
}


// Throttle as sent to the receiver, 0..100
pub fn throttle_pct() -> i32 {
	(i32::from(THROTTLE_US.load(Relaxed)) - 1000).clamp(0, 1000) / 10
}


#[cfg(test)]
mod tests {
	use super::*;


	#[test]
	fn expo_endpoints() {
		let r = Rate { rate: 100, expo: 50 };
		assert_eq!(expo_rate(1000, r), 1000);
		assert_eq!(expo_rate(-1000, r), -1000);
		assert!(expo_rate(500, r) < 500);
		assert_eq!(expo_rate(1000, Rate { rate: 50, expo: 0 }), 500);
	}


	#[test]
	fn expo_monotonic() {
		for expo in (-100..=100).step_by(10) {
			let r = Rate { rate: 100, expo };
			assert_eq!(expo_rate(0, r), 0);
			assert_eq!(expo_rate(1000, r), 1000);
			assert_eq!(expo_rate(-1000, r), -1000);
			let mut prev = -1000;
			for x in (-1000..=1000).step_by(5) {
				let y = expo_rate(x, r);
				assert!(y >= prev && (-1000..=1000).contains(&y), "expo {expo} x {x} y {y}");
				assert_eq!(y, -expo_rate(-x, r));
				prev = y;
			}
		}
		assert!(expo_rate(500, Rate { rate: 100, expo: -50 }) > 500);
	}


	#[test]
	fn curve_linear() {
		let c = [-1000, -500, 0, 500, 1000];
		for x in [-1000, -700, 0, 300, 1000] {
			assert_eq!(curve5(x, &c), x);
		}
	}
}
