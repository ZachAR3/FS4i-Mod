// App-link command handling (JSON lines over BLE, see PROTOCOL.md), model/radio storage,
// stick calibration, flight timers and the status stream.

use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use esp_idf_svc::nvs::EspDefaultNvsPartition;
use serde_json::{json, Value};

use crate::ble::Ble;
use crate::config::{CH_THR, PPM_MAX_CH, THROTTLE_SAFE_MAX};
use crate::model::*;
use crate::modes::Mode;
use crate::{afhds2a, mixer, ppm, status};


// Things the main loop has to do on the app's behalf
pub enum Action {
	RestartRadio, // binding or model changed
	Bind(crate::bind::Opts),
	Probe, // radio register/IO self-check (bind::probe)
	Reboot(Mode),
}


struct CalCapture {
	min: [u16; 4],
	max: [u16; 4],
}


pub struct App {
	store: Store,
	pub radio: Radio,
	pub model_idx: usize,
	pub model: Model,
	cal: Option<CalCapture>,
	stream: bool,
	conns: usize, // links at the last tick
	linked_at: Instant, // last new connection
	last_stream: Instant,
	last_tick: Instant,
	pub timer_us: [u64; 2], // whole ms per pass would lose ~15 %
}


const IN_FLIGHT: &str = "lower the throttle first, not while flying";


// FLY, throttle unlocked and the stick up: we may be in the air
pub fn in_flight() -> bool {
	let mut c = [0u16; PPM_MAX_CH];
	let n = ppm::read(&mut c);
	let armed = afhds2a::ARMED.load(Relaxed);
	status::mode() == Mode::Fly && armed && ppm::fresh() && n >= 4 && c[CH_THR] >= THROTTLE_SAFE_MAX
}


// A JSON value as an index, usize::MAX (never valid) unless it is a whole number that fits
fn index(v: &Value) -> usize {
	v.as_u64().and_then(|i| usize::try_from(i).ok()).unwrap_or(usize::MAX)
}


fn ok(cmd: &str) -> Value {
	json!({"t": "ok", "cmd": cmd})
}


fn err(cmd: &str, msg: impl ToString) -> Value {
	json!({"t": "err", "cmd": cmd, "msg": msg.to_string()})
}


impl App {
	pub fn new(nvs: &EspDefaultNvsPartition) -> anyhow::Result<Self> {
		let store = Store::open(nvs)?;
		let radio = store.radio();
		let model_idx = usize::from(radio.active_model);
		let model = store.model(model_idx);
		log::info!("model {} '{}'", model_idx + 1, model.name);
		let app = Self {
			store,
			radio,
			model_idx,
			model,
			cal: None,
			stream: true,
			conns: 0,
			linked_at: Instant::now(),
			last_stream: Instant::now(),
			last_tick: Instant::now(),
			timer_us: [0; 2],
		};
		mixer::install(mixer::Mixer::new(app.model.clone(), app.radio.cal));
		app.push_options();
		Ok(app)
	}


	// Mirror model + radio options into the packet timer.
	fn push_options(&self) {
		let fs = std::array::from_fn(|i| self.model.outputs[i].failsafe.unwrap_or(0x0FFF));
		let (m, r) = (&self.model, &self.radio);
		afhds2a::configure(m.telemetry, m.send_failsafe, m.send_settings, m.servo_hz, fs);
		afhds2a::configure_rf(r.rf_power, r.rf_pa_mode, r.rf_freq_offset, r.rf_vco_per_hop);
	}


	// `same_model`: a live edit of the active model (false: switched to or reset to another one)
	fn apply_model(&mut self, m: Model, same_model: bool) -> bool {
		let rebind = m.binding != self.model.binding;
		self.model = m;
		let (model, cal) = (self.model.clone(), self.radio.cal);
		mixer::with(|mx| {
			mx.set_model(model, same_model);
			mx.cal = cal;
		});
		self.push_options();
		rebind
	}


	// The current radio settings with the fields of `patch` (a JSON object) applied.
	fn merged_radio(&self, patch: &Value) -> Result<Radio, serde_json::Error> {
		let mut cur = serde_json::to_value(&self.radio)?;
		if let (Some(dst), Some(src)) = (cur.as_object_mut(), patch.as_object()) {
			for (k, val) in src {
				dst.insert(k.clone(), val.clone());
			}
		}
		serde_json::from_value(cur)
	}


	// Store a new binding (from bind mode) in the active model.
	pub fn set_binding(&mut self, b: Binding) {
		let mut m = self.model.clone();
		m.binding = b;
		self.apply_model(m, true);
		if let Err(e) = self.store.save_model(self.model_idx, &self.model) {
			log::warn!("saving binding failed: {e:?}");
		}
	}


	pub fn handle(&mut self, line: &str, ble: &Ble) -> Option<Action> {
		let v: Value = match serde_json::from_str(line) {
			Ok(v) => v,
			Err(e) => {
				ble.send_line(&err("?", format!("bad JSON: {e}")).to_string());
				return None;
			}
		};
		let cmd = v["cmd"].as_str().unwrap_or("").to_string();
		// get_model / set_model work on the active model unless idx says otherwise
		// (anything that isn't a slot number is refused below)
		let idx = match &v["idx"] {
			Value::Null => self.model_idx,
			i => index(i),
		};
		let mut action = None;
		let reply = match cmd.as_str() {
			"get_model" | "set_model" | "select_model" if idx >= MAX_MODELS => err(&cmd, "no such model"),
			"bind" | "probe" if status::mode() != Mode::Fly => err(&cmd, "only in FLY mode"),
			// These stop the radio, so never with the throttle up
			"bind" | "probe" | "mode" | "select_model" | "reset_model" if in_flight() => err(&cmd, IN_FLIGHT),
			"range" if v["on"].as_bool() == Some(true) && in_flight() => err(&cmd, IN_FLIGHT),
			// Live tuning and calibration change the link or the sticks under the pilot.
			// A bare hop / rf only reads, and Bluetooth power alone is harmless
			"hop" | "rf" if in_flight() && v.as_object().is_some_and(|o| o.len() > 1) => err(&cmd, IN_FLIGHT),
			"set_radio" if in_flight() && v["radio"].as_object().is_some_and(|o| o.keys().any(|k| k != "ble_dbm")) => {
				err(&cmd, IN_FLIGHT)
			}
			"cal_start" if in_flight() => err(&cmd, IN_FLIGHT),
			"hello" => json!({
				"t": "hello",
				"fw": env!("CARGO_PKG_VERSION"),
				"mode": status::mode().name(),
				"model": self.model_idx,
				"models": self.store.model_names(),
			}),
			"status" => self.status_json(),
			"stream" => {
				self.stream = v["on"].as_bool().unwrap_or(true);
				ok(&cmd)
			}
			"list_models" => json!({"t": "models", "names": self.store.model_names(), "active": self.model_idx}),
			"get_model" => {
				let m = if idx == self.model_idx { self.model.clone() } else { self.store.model(idx) };
				json!({"t": "model", "idx": idx, "model": m})
			}
			"set_model" => match serde_json::from_value::<Model>(v["model"].clone()).map(|mut m| {
				m.sanitize(); // before the binding comparison: sanitize normalises hop_offset
				m
			}) {
				Ok(m) if idx == self.model_idx && m.binding != self.model.binding && in_flight() => err(&cmd, IN_FLIGHT),
				Ok(m) => {
					let saved = self.store.save_model(idx, &m);
					if idx == self.model_idx && self.apply_model(m, true) {
						action = Some(Action::RestartRadio);
					}
					match saved {
						Ok(()) => ok(&cmd),
						Err(e) => err(&cmd, format!("applied but not saved: {e}")),
					}
				}
				Err(e) => err(&cmd, e),
			},
			"reset_model" => {
				let m = Model { name: format!("Model {}", self.model_idx + 1), ..Default::default() };
				let _ = self.store.save_model(self.model_idx, &m);
				if self.apply_model(m, false) {
					action = Some(Action::RestartRadio);
				}
				ok(&cmd)
			}
			"select_model" => {
				self.model_idx = idx;
				self.radio.active_model = idx as u8;
				let _ = self.store.save_radio(&self.radio);
				let m = self.store.model(idx);
				self.apply_model(m, false);
				self.timer_us = [0; 2];
				action = Some(Action::RestartRadio);
				ok(&cmd)
			}
			"get_radio" => json!({"t": "radio", "radio": self.radio}),
			// Only the fields present change, so an older copy in the app can't undo live RF tuning
			"set_radio" => match self.merged_radio(&v["radio"]) {
				Ok(mut r) => {
					r.active_model = self.radio.active_model;
					r.sanitize();
					if r.ble_dbm != self.radio.ble_dbm {
						crate::ble::set_power(r.ble_dbm);
					}
					self.radio = r;
					let cal = self.radio.cal;
					mixer::with(|mx| mx.cal = cal);
					self.push_options();
					match self.store.save_radio(&self.radio) {
						Ok(()) => ok(&cmd),
						Err(e) => err(&cmd, e),
					}
				}
				Err(e) => err(&cmd, e),
			},
			"aux" => {
				let n = index(&v["n"]);
				let val = v["v"].as_i64().unwrap_or(0).clamp(-1000, 1000) as i16;
				if n < NUM_AUX {
					mixer::with(|mx| mx.aux[n] = val);
					ok(&cmd)
				} else {
					err(&cmd, "aux 0..7")
				}
			}
			"cal_start" => {
				self.cal = Some(CalCapture { min: [u16::MAX; 4], max: [0; 4] });
				json!({"t": "ok", "cmd": cmd, "msg": "move all sticks to their ends, then centre them and send cal_stop"})
			}
			"cal_stop" => match self.cal.take() {
				_ if !ppm::fresh() => err(&cmd, "no stick signal; calibration unchanged"),
				Some(c) if c.max.iter().zip(&c.min).all(|(mx, mn)| mx > mn && mx - mn > 400) => {
					let mut now = [0u16; PPM_MAX_CH];
					ppm::read(&mut now);
					for i in 0..4 {
						let mid = (c.min[i] + c.max[i]) / 2;
						let center = if i == CH_THR { mid } else { now[i].clamp(c.min[i] + 1, c.max[i] - 1) };
						self.radio.cal[i] = Cal { min: c.min[i], center, max: c.max[i] };
					}
					let cal = self.radio.cal;
					mixer::with(|mx| mx.cal = cal);
					let _ = self.store.save_radio(&self.radio);
					json!({"t": "radio", "radio": self.radio})
				}
				_ => err(&cmd, "not all sticks moved far enough; calibration unchanged"),
			},
			"timer_reset" => {
				let n = index(&v["n"]);
				if n < 2 {
					self.timer_us[n] = 0;
				}
				ok(&cmd)
			}
			"range" => {
				let on = v["on"].as_bool().unwrap_or(false);
				status::RANGE_CHECK.store(on, Relaxed);
				afhds2a::set_range_check(on);
				ok(&cmd)
			}
			"bind" => {
				// optional tunables (see bind::Opts); unknown/missing fields use defaults
				action = Some(Action::Bind(serde_json::from_value(v.clone()).unwrap_or_default()));
				json!({"t": "ok", "cmd": cmd, "msg": "binding: receiver must be in bind mode"})
			}
			"hop" => {
				// live hop-sync test: {"cmd":"hop","offset":0..15,"flag":bool}, both optional
				let off = v["offset"].as_u64().map(|o| o as u8);
				let flag = v["flag"].as_bool();
				let (o, f) = afhds2a::set_hop(off, flag);
				json!({"t": "hop", "offset": o, "flag": f})
			}
			"rf" => {
				// live RF tuning & diagnostics (all fields optional; save=true persists to NVS)
				if let Some(p) = v["power"].as_u64() {
					self.radio.rf_power = (p as u8) & 0x1F;
				}
				if let Some(m) = v["pa_mode"].as_u64() {
					self.radio.rf_pa_mode = (m as u8).min(2);
				}
				if let Some(lo) = v["freq_offset"].as_i64() {
					self.radio.rf_freq_offset = lo.clamp(-300, 300) as i16;
				}
				if let Some(vco) = v["vco_per_hop"].as_bool() {
					self.radio.rf_vco_per_hop = vco;
				}
				if let Some(ss) = v["send_settings"].as_bool() {
					self.model.send_settings = ss;
				}
				if let Some(hz) = v["servo_hz"].as_u64() {
					self.model.servo_hz = (hz as u16).clamp(50, 400);
				}
				self.push_options();
				if v["save"].as_bool() == Some(true) {
					let _ = self.store.save_radio(&self.radio);
					let _ = self.store.save_model(self.model_idx, &self.model);
				}
				let mut reply = serde_json::to_value(afhds2a::rf_state()).unwrap_or_default();
				reply["t"] = "rf".into();
				reply
			}
			"ppm_watch" => crate::ppmwatch::report(),
			"probe" => {
				action = Some(Action::Probe);
				ok(&cmd)
			}
			"mode" => match v["to"].as_str().and_then(Mode::from_name) {
				Some(m) => {
					action = Some(Action::Reboot(m));
					ok(&cmd)
				}
				None => err(&cmd, "to: fly|sim|config"),
			},
			_ => err(&cmd, "unknown command"),
		};
		ble.send_line(&reply.to_string());
		action
	}


	// Called every main-loop pass: timers, calibration capture, status stream.
	pub fn tick(&mut self, ble: Option<&Ble>) {
		let dt = self.last_tick.elapsed();
		self.last_tick = Instant::now();
		let thr_pct = mixer::throttle_pct();
		for (i, t) in self.model.timers.iter().take(2).enumerate() {
			let run = match t.mode {
				TimerMode::Off => false,
				TimerMode::Always => true,
				TimerMode::ThrottleAbove { pct } => thr_pct > i32::from(pct),
			};
			if run {
				self.timer_us[i] += dt.as_micros() as u64;
			}
		}
		if let Some(c) = self.cal.as_mut() {
			let mut now = [0u16; PPM_MAX_CH];
			if ppm::read(&mut now) >= 4 && ppm::fresh() {
				for i in 0..4 {
					c.min[i] = c.min[i].min(now[i]);
					c.max[i] = c.max[i].max(now[i]);
				}
			}
		}
		// Timers and calibration run without Bluetooth too, the rest is the status stream
		let Some(ble) = ble else { return };
		// A new connection gets the stream again (the app turns it off while in the background),
		// but only after it had time for its MTU exchange: a status at MTU 23 is ~40 notifications
		let conns = ble.connected_count();
		let connected = conns > 0;
		if conns > self.conns {
			self.linked_at = Instant::now();
			self.stream = true;
			self.last_stream = Instant::now() + Duration::from_millis(1500);
		}
		self.conns = conns;
		// On a small MTU (generic BLE terminals) one status per second is plenty
		let period = Duration::from_millis(if ble.mtu() < 100 { 1000 } else { 200 });
		// Paused during a Wi-Fi OTA so it can't starve the upload; skipped (never queued) if congested
		if self.stream
			&& status::OTA_PCT.load(Relaxed) < 0
			&& connected
			&& Instant::now().saturating_duration_since(self.last_stream) >= period
			&& !ble.congested()
		{
			self.last_stream = Instant::now();
			ble.send_line(&self.status_json().to_string());
		}
		// ppm_evt lines (incl. the ones from before the link), once the app has subscribed
		if ble.subscribed() && self.linked_at.elapsed() >= Duration::from_secs(2) && !ble.congested() {
			if let Some(ev) = crate::ppmwatch::take_unsent() {
				ble.send_line(&ev.to_string());
			}
		}
	}


	// Seconds shown for timer `i` (counting down if it has a countdown).
	pub fn timer_secs(&self, i: usize) -> i64 {
		let s = (self.timer_us[i] / 1_000_000) as i64;
		match self.model.timers.get(i) {
			Some(t) if t.countdown_s > 0 => i64::from(t.countdown_s) - s,
			_ => s,
		}
	}


	pub fn status_json(&self) -> Value {
		let mut raw = [0u16; PPM_MAX_CH];
		let n = ppm::read(&mut raw);
		let (fm, cut, sticks, aux, button) =
			mixer::with(|m| (m.fm, m.cut_active, m.sticks_pm, m.aux, m.button_value())).unwrap_or_default();
		let out: Vec<u16> = afhds2a::OUT.iter().map(|v| v.load(Relaxed)).collect();
		let now_ms = (unsafe { esp_idf_svc::sys::esp_timer_get_time() } / 1000) as u32;
		let rx_age = now_ms.wrapping_sub(afhds2a::RX_LAST_MS.load(Relaxed));
		let lt = afhds2a::link_timing();
		let (ppm_bad, ppm_odd, ppm_rej, ppm_iv) = ppm::stats();
		let rf = afhds2a::rf_state();
		json!({
			"t": "st",
			"mode": status::mode().name(),
			"model": self.model_idx,
			"name": self.model.name,
			"fm": fm,
			"fm_name": self.model.flight_modes.get(fm).map(|f| f.name.as_str()).unwrap_or(""),
			"raw": &raw[..n.min(4)],
			"sticks": sticks,
			"out": out,
			"aux": aux,
			"button": button,
			"ppm": ppm::fresh(),
			"armed": afhds2a::ARMED.load(Relaxed),
			"cut": cut,
			"range": status::RANGE_CHECK.load(Relaxed),
			"pkts": afhds2a::packets_sent(),
			"hop": {"offset": afhds2a::HOP_OFFSET.load(Relaxed), "flag": afhds2a::HOP_FLAG.load(Relaxed)},
			"rf": {
				"pwr": rf.power, "pa": rf.pa_mode, "lo": rf.freq_offset, "vco": rf.vco_per_hop,
				"hz": rf.servo_hz, "cfg_pkts": rf.settings_sent,
			},
			"timing": {
				"late": lt.late, "skip": lt.skipped, "gap_max": lt.gap_max, "run_max": lt.run_max,
				"tx_off": lt.tx_off_grid, "tx_err_max": lt.tx_err_max, "mix_busy": lt.mix_busy,
				"saves": status::FLASH_SAVES.load(Relaxed), "ble_drops": crate::ble::NOTIFY_DROPS.load(Relaxed),
				"ppm_frames": ppm::frames(), "ppm_bad": ppm_bad, "ppm_odd": ppm_odd, "ppm_rej": ppm_rej,
				"ppm_iv_max": ppm_iv, "ble_itvl": crate::ble::Ble::intervals(),
			},
			"timers": [self.timer_secs(0), self.timer_secs(1)],
			"cal": self.cal.is_some(),
			"rx": if self.model.telemetry && afhds2a::RX_PACKETS.load(Relaxed) > 0 {
				json!({
					"v": f32::from(afhds2a::RX_VOLT_CV.load(Relaxed)) / 100.0,
					"rssi": afhds2a::RX_RSSI.load(Relaxed),
					"lq": afhds2a::RX_LQI.load(Relaxed),
					"age_ms": rx_age,
					"n": afhds2a::RX_PACKETS.load(Relaxed),
				})
			} else {
				Value::Null
			},
		})
	}
}
