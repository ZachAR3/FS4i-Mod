// Model memories and radio-wide settings. Stored in NVS as compact JSON and exchanged with
// the app as JSON, so the app can show/edit every field by name. Units:
//   per-mille positions: -1000..=1000 = full stick / full servo throw (1000..2000 us)
//   percentages: weights, rates, endpoints (100 = normal, up to 150)
//   us: raw pulse widths (calibration, failsafe, throttle cut)

use std::sync::atomic::Ordering::Relaxed;

use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault};
use serde::{Deserialize, Serialize};

use crate::config;

pub const MAX_MODELS: usize = 3;
pub const NUM_OUT: usize = 8; // CH1..CH8 driven by the mixer; CH9..14 stay 1500
pub const NUM_AUX: usize = 8; // virtual switches set from the app (later: physical switches)
pub const MAX_MIXES: usize = 8;
pub const MAX_LOGIC: usize = 8;
pub const MAX_FM: usize = 3;

const NS: &str = "models";


// A value source for mixes, conditions and flight-mode selection.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(tag = "src", rename_all = "snake_case")]
pub enum Source {
	#[default]
	None,
	// Always +1000 (an always-on condition).
	On,
	// Calibrated stick 0..3 = ail, ele, thr, rud (before rates)
	Stick { n: u8 },
	// Virtual switch 0..7 (set from the app; physical switches later).
	Aux { n: u8 },
	// Logical switch result (+1000 true / -1000 false).
	Logic { n: u8 },
	// Mixer result 0..7: ail, ele, thr, rud (or the wing/tail mix replacing them), 4..7 free mixes
	Out { n: u8 },
	// The stock bind button, as set up in `Model.button` (single presses)
	Button,
}


// What a single press of the bind button does to Source::Button. Ten quick presses always bind.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ButtonMode {
	// -1000 / +1000, flips on every press (starts at -1000)
	Toggle,
	// Steps through these values, one per press, back to the first after the last
	Cycle { steps: Vec<i16> },
	// +1000 for `ms` after each press, -1000 otherwise
	Pulse { ms: u16 },
}


impl Default for ButtonMode {
	fn default() -> Self {
		ButtonMode::Toggle
	}
}


pub const MAX_BUTTON_STEPS: usize = 6;


impl Source {
	// Throttle cut and the power-on throttle lock hold every channel fed by one of these
	pub fn is_throttle(self) -> bool {
		matches!(self, Source::Out { n: 2 } | Source::Stick { n: 2 })
	}
}


#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Wing {
	#[default]
	Normal,
	// Two aileron servos: mixer results 0 and 4, also used as flaps (flap = flight-mode flap position).
	Flaperon,
	// Delta / flying wing: mixer results 0 and 1 are the left and right elevon (aileron + elevator mixed).
	Elevon,
}


#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Tail {
	#[default]
	Normal,
	// Mixer results 1 and 3 as ruddervators (elevator + rudder mixed).
	VTail,
}


#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct Rate {
	// Travel in % of full stick (100 = full, 50 = "50 % stick limit").
	pub rate: i16,
	// Expo in % (-100..100). Positive = softer around centre.
	pub expo: i16,
}


impl Default for Rate {
	fn default() -> Self {
		Self { rate: 100, expo: 0 }
	}
}


#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct FlightMode {
	pub name: String,
	// Rates for aileron, elevator, rudder.
	pub rates: [Rate; 3],
	// Trims for ail, ele, thr, rud in per-mille (added after rates).
	pub trims: [i16; 4],
	// Flap position (per-mille) used by flaperons and flap->elevator.
	pub flap: i16,
}


impl Default for FlightMode {
	fn default() -> Self {
		Self { name: "Normal".into(), rates: [Rate::default(); 3], trims: [0; 4], flap: 0 }
	}
}


#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Throttle {
	// 5-point curve: output (per-mille) at stick -1000, -500, 0, 500, 1000.
	pub curve: [i16; 5],
	// Throttle cut: while this source is active (> 0), the throttle channel is forced to `cut_us`.
	pub cut: Source,
	pub cut_us: u16,
}


impl Default for Throttle {
	fn default() -> Self {
		Self { curve: [-1000, -500, 0, 500, 1000], cut: Source::Aux { n: 3 }, cut_us: 1000 }
	}
}


// Mixer result `dst` += weight% * src + offset, while `when` is active (or always if None).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Mix {
	pub name: String,
	pub src: Source,
	pub dst: u8,
	pub weight: i16,
	pub offset: i16,
	pub when: Source,
	// Optional 5-point curve applied to the source first.
	pub curve: Option<[i16; 5]>,
}


impl Default for Mix {
	fn default() -> Self {
		Self { name: String::new(), src: Source::None, dst: 0, weight: 100, offset: 0, when: Source::None, curve: None }
	}
}


#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum LogicOp {
	#[default]
	Off,
	// a > value
	Gt,
	// a < value
	Lt,
	// |a| > value
	AbsGt,
	// a > 0 && b > 0
	And,
	// a > 0 || b > 0
	Or,
}


#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Logic {
	pub name: String,
	pub op: LogicOp,
	pub a: Source,
	pub b: Source,
	pub value: i16,
}


// Servo settings of one receiver channel.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Output {
	pub reverse: bool,
	// Sub-trim in us.
	pub subtrim: i16,
	// Endpoints in % of normal throw (100 = 1000..2000 us, up to 150).
	pub min: i16,
	pub max: i16,
	// Servo slow-down: milliseconds for full travel (0 = instant).
	pub speed_ms: u16,
	// Failsafe pulse in us sent to the receiver (None = receiver holds last value).
	pub failsafe: Option<u16>,
}


impl Default for Output {
	fn default() -> Self {
		Self { reverse: false, subtrim: 0, min: 100, max: 100, speed_ms: 0, failsafe: None }
	}
}


#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(tag = "run", rename_all = "snake_case")]
pub enum TimerMode {
	#[default]
	Off,
	Always,
	// Runs while throttle output is above this % (0..100).
	ThrottleAbove { pct: u8 },
}


#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct TimerCfg {
	pub name: String,
	pub mode: TimerMode,
	// Count down from this (seconds); 0 = count up.
	pub countdown_s: u32,
}


// The AFHDS 2A binding this model talks to the receiver with.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Binding {
	pub tx_id: [u8; 4],
	pub rx_id: [u8; 4],
	// Hop channels in OUR transmit order.
	pub hops: [u8; 16],
	// Receiver-side index of hops[0].
	pub hop_offset: u8,
}


impl Default for Binding {
	// The stock FS-i4 binding captured from U5 (receiver already bound to it).
	fn default() -> Self {
		Self {
			tx_id: config::TX_ID,
			rx_id: config::RX_ID,
			hops: config::HOP_TABLE,
			hop_offset: config::HOP_INDEX_OFFSET,
		}
	}
}


#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Model {
	pub name: String,
	pub binding: Binding,
	pub wing: Wing,
	pub tail: Tail,
	// Aileron differential in %: reduces the down-going aileron throw.
	pub ail_diff: i16,
	pub ail_to_rud: i16,
	pub flap_to_ele: i16,
	pub flight_modes: Vec<FlightMode>,
	// Selects the flight mode: value < -333 -> FM1, -333..333 -> FM2, > 333 -> FM3.
	pub fm_source: Source,
	pub throttle: Throttle,
	pub mixes: Vec<Mix>,
	pub logic: Vec<Logic>,
	// What each receiver channel CH1..CH8 carries. Models saved before this existed get every
	// channel straight from the mixer result of the same number.
	#[serde(default = "straight_channels")]
	pub channels: [Source; NUM_OUT],
	pub outputs: Vec<Output>,
	pub timers: Vec<TimerCfg>,
	// Send per-channel failsafe values to the receiver (AFHDS 2A failsafe packets).
	pub send_failsafe: bool,
	// Send AFHDS 2A settings packets (`0xAA`, PWM refresh rate) on start and every ~5 s.
	pub send_settings: bool,
	// Receiver PWM servo refresh rate in Hz (50..=400; 50 = standard analog servos).
	pub servo_hz: u16,
	// Listen for receiver telemetry between packets (RX voltage, signal). Experimental.
	pub telemetry: bool,
	// What a single press of the bind button does (Source::Button)
	pub button: ButtonMode,
}


fn straight_channels() -> [Source; NUM_OUT] {
	std::array::from_fn(|n| Source::Out { n: n as u8 })
}


// CH5/CH6 used to get their switches through these two mixes instead of `channels`
fn old_switch_mixes() -> Vec<Mix> {
	vec![
		Mix { name: "CH5".into(), src: Source::Aux { n: 0 }, dst: 4, ..Default::default() },
		Mix { name: "CH6".into(), src: Source::Aux { n: 1 }, dst: 5, ..Default::default() },
	]
}


impl Default for Model {
	fn default() -> Self {
		let mut outputs = vec![Output::default(); NUM_OUT];
		outputs[2].failsafe = Some(1000); // throttle low on signal loss (used if send_failsafe)
		// AETR like the stock radio, CH5/CH6 on the two 3-position switches, CH7/CH8 on on/off switches
		let mut channels = straight_channels();
		for (ch, n) in [(4, 0), (5, 1), (6, 4), (7, 5)] {
			channels[ch] = Source::Aux { n };
		}
		Self {
			name: "Model".into(),
			binding: Binding::default(),
			wing: Wing::Normal,
			tail: Tail::Normal,
			ail_diff: 0,
			ail_to_rud: 0,
			flap_to_ele: 0,
			flight_modes: vec![FlightMode::default()],
			fm_source: Source::Aux { n: 2 },
			throttle: Throttle::default(),
			mixes: vec![],
			logic: vec![],
			channels,
			outputs,
			timers: vec![
				TimerCfg { name: "Flight".into(), mode: TimerMode::ThrottleAbove { pct: 5 }, countdown_s: 0 },
				TimerCfg { name: "Total".into(), mode: TimerMode::Always, countdown_s: 0 },
			],
			send_failsafe: false,
			send_settings: true,
			servo_hz: 50,
			telemetry: false,
			button: ButtonMode::Toggle,
		}
	}
}


impl Model {
	// Clamp list lengths so a bad upload can't blow up memory or the mixer.
	pub fn sanitize(&mut self) {
		if self.flight_modes.is_empty() {
			self.flight_modes.push(FlightMode::default());
		}
		self.flight_modes.truncate(MAX_FM);
		self.mixes.truncate(MAX_MIXES);
		self.logic.truncate(MAX_LOGIC);
		self.outputs.resize_with(NUM_OUT, Output::default);
		self.timers.truncate(2);
		// An untouched old model: same servo positions, with the two switches straight on CH5/CH6
		let untouched = self.channels == straight_channels() && self.mixes == old_switch_mixes() && self.logic.is_empty();
		if untouched && self.wing != Wing::Flaperon {
			self.mixes.clear();
			self.channels[4] = Source::Aux { n: 0 };
			self.channels[5] = Source::Aux { n: 1 };
		}
		for o in &mut self.outputs {
			o.min = o.min.clamp(0, 150);
			o.max = o.max.clamp(0, 150);
			o.failsafe = o.failsafe.map(|f| f.clamp(750, 2250));
		}
		// cut_us goes straight into the throttle channel, past the mixer's own output clamp
		self.throttle.cut_us = self.throttle.cut_us.clamp(750, 2250);
		for m in &mut self.mixes {
			m.dst = m.dst.min(NUM_OUT as u8 - 1);
		}
		self.servo_hz = self.servo_hz.clamp(50, 400);
		match &mut self.button {
			ButtonMode::Cycle { steps } if steps.len() < 2 => self.button = ButtonMode::Toggle,
			ButtonMode::Cycle { steps } => {
				steps.truncate(MAX_BUTTON_STEPS);
				steps.iter_mut().for_each(|v| *v = (*v).clamp(-1000, 1000));
			}
			ButtonMode::Pulse { ms } => *ms = (*ms).clamp(50, 10_000),
			ButtonMode::Toggle => {}
		}
		self.binding.hop_offset &= 15;
		truncate_utf8(&mut self.name, 16);
	}
}


// Cuts s to at most max bytes without splitting a character (String::truncate panics there)
pub fn truncate_utf8(s: &mut String, max: usize) {
	if s.len() > max {
		let mut n = max;
		while !s.is_char_boundary(n) {
			n -= 1;
		}
		s.truncate(n);
	}
}


#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Cal {
	pub min: u16,
	pub center: u16,
	pub max: u16,
}


impl Default for Cal {
	fn default() -> Self {
		Self { min: 1000, center: 1500, max: 2000 }
	}
}


// Radio-wide settings (not per model).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Radio {
	// Stick calibration in PPM us for ail, ele, thr, rud.
	pub cal: [Cal; 4],
	pub active_model: u8,
	// Bluetooth transmit power in dBm (-12..9). Low keeps it out of the control link's way.
	pub ble_dbm: i8,
	// A7105 TX power register 0x28 (`0x00..=0x1F`; `0x1F` = PAC=3 TBG=7 max).
	pub rf_power: u8,
	// Front-end PA/LNA switch mode, see a7105::PA_*
	pub rf_pa_mode: u8,
	// A7105 LO base frequency fine-tuning (-300..=300, ~1 kHz/step), as DIY-Multiprotocol.
	pub rf_freq_offset: i16,
	// VCO bank calibrated per hop channel (true) or Multiprotocol's fixed 0x0A (false)
	pub rf_vco_per_hop: bool,
}


impl Default for Radio {
	fn default() -> Self {
		// Throttle centre at mid-travel too: the stock MCU outputs 1000..2000.
		Self {
			cal: [Cal::default(); 4],
			active_model: 0,
			ble_dbm: -12,
			rf_power: config::A7105_TX_POWER,
			rf_pa_mode: 0,
			rf_freq_offset: 0,
			rf_vco_per_hop: true,
		}
	}
}


impl Radio {
	pub fn sanitize(&mut self) {
		self.active_model = self.active_model.min(MAX_MODELS as u8 - 1);
		self.ble_dbm = self.ble_dbm.clamp(-12, 9);
		self.rf_power &= 0x1F;
		self.rf_pa_mode = self.rf_pa_mode.min(2);
		self.rf_freq_offset = self.rf_freq_offset.clamp(-300, 300);
	}
}


pub struct Store {
	nvs: EspNvs<NvsDefault>,
}


impl Store {
	pub fn open(part: &EspDefaultNvsPartition) -> anyhow::Result<Self> {
		Ok(Self { nvs: EspNvs::new(part.clone(), NS, true)? })
	}


	fn load<T: for<'de> Deserialize<'de>>(&self, key: &str) -> Option<T> {
		let len = self.nvs.blob_len(key).ok().flatten()?;
		let mut buf = vec![0u8; len];
		let b = self.nvs.get_blob(key, &mut buf).ok().flatten()?;
		match serde_json::from_slice(b) {
			Ok(v) => Some(v),
			Err(e) => {
				log::warn!("settings '{key}' unreadable ({e}), using defaults");
				None
			}
		}
	}


	fn save<T: Serialize>(&self, key: &str, v: &T) -> anyhow::Result<()> {
		let b = serde_json::to_vec(v)?;
		crate::status::FLASH_SAVES.fetch_add(1, Relaxed);
		self.nvs.set_blob(key, &b)?;
		Ok(())
	}


	pub fn radio(&self) -> Radio {
		let mut r: Radio = self.load("radio").unwrap_or_default();
		r.sanitize();
		r
	}


	pub fn save_radio(&self, r: &Radio) -> anyhow::Result<()> {
		self.save("radio", r)
	}


	pub fn model(&self, idx: usize) -> Model {
		let mut m: Model = self.load(&format!("m{idx}")).unwrap_or_else(|| Model {
			name: format!("Model {}", idx + 1),
			..Default::default()
		});
		m.sanitize();
		m
	}


	pub fn save_model(&self, idx: usize, m: &Model) -> anyhow::Result<()> {
		self.save(&format!("m{idx}"), m)
	}


	// Names of all model slots (for the app's model list).
	pub fn model_names(&self) -> Vec<String> {
		(0..MAX_MODELS).map(|i| self.model(i).name).collect()
	}
}
