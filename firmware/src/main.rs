// FS-i4 / Reely HT-4 ESP32-C3 transmitter firmware:
//   FLY    : stock sticks (PPM, GPIO3) -> mixer -> AFHDS 2A via the A7105
//   SIM    : radio off, mixer -> Bluetooth gamepad for PC simulators
//   CONFIG : radio off, Wi-Fi: firmware updates over HTTP, last FLY log at GET /log
// The app link (Bluetooth, PROTOCOL.md) runs in every mode.
// Mode: power-on stick combo, the app, `mode <x>` on the USB console, or POST /mode/<x>.


mod a7105;
mod afhds2a;
mod app;
mod ble;
mod bind;
mod button;
mod config;
mod console;
mod display;
mod flightlog;
mod logcap;
mod mixer;
mod model;
mod modes;
mod net;
mod ppm;
mod ppmwatch;
mod secrets;
mod status;

use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::i2c::{I2cConfig, I2cDriver};
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::hal::units::Hertz;
use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault};
use esp_idf_svc::ota::EspOta;
use esp_idf_svc::timer::EspTaskTimerService;
use serde_json::json;

use app::{Action, App};
use config::*;
use display::Display;
use flightlog::{FlightLog, Rec};
use modes::Mode;


fn mark_valid() {
	match EspOta::new().and_then(|mut o| o.mark_running_slot_valid()) {
		Ok(()) => log::info!("firmware marked valid"),
		Err(e) => log::warn!("mark valid failed: {e:?}"),
	}
}


// Increments and returns a boot counter (shown in the flight log).
fn next_boot_number(nvs: &EspDefaultNvsPartition) -> u32 {
	let Ok(s) = EspNvs::<NvsDefault>::new(nvs.clone(), "tx", true) else { return 0 };
	let n = s.get_u32("boots").ok().flatten().unwrap_or(0) + 1;
	let _ = s.set_u32("boots", n);
	n
}


fn start_radio(timers: &EspTaskTimerService, app: &App) -> Option<afhds2a::Transmitter> {
	match afhds2a::Transmitter::start(timers, &app.model.binding) {
		Ok(t) => Some(t),
		Err(e) => {
			log::error!("radio start failed: {e:?}");
			None
		}
	}
}


fn main() -> anyhow::Result<()> {
	esp_idf_svc::sys::link_patches();
	logcap::init();

	let p = Peripherals::take()?;
	let sysloop = EspSystemEventLoop::take()?;
	let nvs = EspDefaultNvsPartition::take()?;
	let timers = EspTaskTimerService::new()?;
	let boot_no = next_boot_number(&nvs);
	log::info!("boot #{boot_no}, fw {}", env!("CARGO_PKG_VERSION"));

	let i2c = I2cDriver::new(p.i2c0, p.pins.gpio5, p.pins.gpio6, &I2cConfig::new().baudrate(Hertz(400_000)))?;
	let mut disp = Display::new(i2c);
	disp.show(&["FS-i4 TX", "boot..."]);

	ppm::begin()?;
	ppmwatch::begin();
	let mode = modes::select_at_boot(&nvs, &mut disp);
	status::set_mode(mode);
	log::info!("boot mode: {}", mode.name());
	if let Err(e) = console::start(nvs.clone()) {
		log::warn!("console unavailable: {e:?}");
	}

	let mut app = App::new(&nvs)?;
	let mut tx = None;
	let mut _net = None;
	let mut flog = None;

	match mode {
		Mode::Fly => {
			tx = start_radio(&timers, &app);
			if tx.is_some() {
				mark_valid();
				let e = afhds2a::SPI_ERRORS.load(Relaxed);
				disp.show(&["SPI test", &format!("err {e}/{}", a7105::SELF_TEST_N), if e == 0 { "OK" } else { "BAD BUS" }]);
				std::thread::sleep(Duration::from_millis(1000));
				flog = Some(FlightLog::new(&nvs, boot_no, e));
			}
		}
		Mode::Sim => {
			a7105::power_down(); // Wi-Fi is never started outside CONFIG
			mark_valid();
		}
		Mode::Config => {
			a7105::power_down();
			disp.show(&["CONFIG", "wifi..."]);
			_net = Some(net::start(p.modem, sysloop.clone(), nvs.clone())?);
			mark_valid(); // only once Wi-Fi + the update endpoint are up
		}
	}

	// App link (and gamepad in SIM). Failure is not fatal: flying works without it.
	let ble = match ble::Ble::start(mode == Mode::Sim, app.radio.ble_dbm) {
		Ok(b) => Some(b),
		Err(e) => {
			log::warn!("Bluetooth unavailable: {e:?}");
			None
		}
	};

	let boot = Instant::now();
	// A reboot (mode switch, panic, brownout) must not reopen the button-bind window
	let power_on = unsafe { esp_idf_svc::sys::esp_reset_reason() } == esp_idf_svc::sys::esp_reset_reason_t_ESP_RST_POWERON;
	let mut last_draw = Instant::now();
	let mut sampler = Sampler::new(boot);
	let mut last = Rec::default();
	let mut sim_out = [1500u16; model::NUM_OUT];
	let mut last_sim = Instant::now();
	let mut last_link_check = Instant::now();
	let mut bind_armed: Option<Instant> = None;
	loop {
		// app commands, then the bind button
		let mut actions = Vec::new();
		if let Some(b) = ble.as_ref() {
			while let Some(line) = b.try_recv() {
				actions.extend(app.handle(&line, b));
			}
		}
		// Ten quick presses only arm a bind; one more press within BIND_CONFIRM_MS starts it. The
		// window doesn't close while a press is still being counted (a late confirm still counts)
		let gesture = button::take();
		let window = Duration::from_millis(BIND_CONFIRM_MS.into());
		let pressing = button::busy() || ppm::button_pending(); // pending: a press not yet qualified
		if gesture.is_none() && !pressing && bind_armed.is_some_and(|t: Instant| t.elapsed() >= window) {
			bind_armed = None;
			ppmwatch::show(["BIND".into(), "cancelled".into(), String::new(), String::new()]);
		}
		// A button bind turns the radio off for ~14 s and saves a new binding even if no receiver
		// answered, so it is only allowed on the bench: FLY, shortly after power-on, throttle unused
		let refusal = || -> Option<[&str; 3]> {
			if mode != Mode::Fly {
				Some(["FLY mode", "only", ""])
			} else if app::in_flight() || afhds2a::THROTTLE_USED.load(Relaxed) {
				Some(["throttle used", "power-cycle", "first"])
			} else if !power_on || boot.elapsed() >= Duration::from_secs(BIND_WINDOW_S.into()) {
				Some(["only after", "power-on", "power-cycle"])
			} else {
				None
			}
		};
		match gesture {
			Some(button::Gesture::Single) if bind_armed.take().is_some() => match refusal() {
				Some(r) => ppmwatch::show(["BIND".into(), r[0].into(), r[1].into(), r[2].into()]),
				None => actions.push(Action::Bind(bind::Opts::default())),
			},
			Some(button::Gesture::Single) => {
				let v = mixer::with(|m| {
					m.button_press();
					m.button_value()
				})
				.unwrap_or(0);
				ppmwatch::show(["BUTTON".into(), "pressed".into(), format!("value {v}"), String::new()]);
			}
			Some(button::Gesture::Bind) => match refusal() {
				Some(r) => {
					bind_armed = None; // or the BIND? prompt would hide the reason
					ppmwatch::show(["BIND".into(), r[0].into(), r[1].into(), r[2].into()]);
				}
				None => bind_armed = Some(Instant::now()),
			},
			None => {}
		}
		if bind_armed.is_some() && !button::busy() {
			ppmwatch::show(["BIND?".into(), "press once".into(), "to confirm".into(), String::new()]);
		}
		let send = |line: &str| {
			if let Some(b) = ble.as_ref() {
				b.send_line(line);
			}
		};
		for a in actions {
			match a {
				Action::RestartRadio if mode == Mode::Fly => {
					drop(tx.take());
					tx = start_radio(&timers, &app);
				}
				Action::Bind(opts) if mode == Mode::Fly => {
					drop(tx.take()); // radio off while binding
					disp.show(&["BIND", "RX in bind", "mode now"]);
					match bind::run(&opts, app.radio.rf_pa_mode, app.radio.rf_freq_offset, |s| log::info!("bind: {s}")) {
						Ok(r) => {
							app.set_binding(r.binding);
							send(&json!({"t": "bind", "ok": true, "two_way": r.two_way, "diag": r.diag}).to_string());
							disp.show(&["BIND", if r.two_way { "OK" } else { "OK one-way" }]);
						}
						Err(e) => {
							send(&json!({"t": "bind", "ok": false, "msg": e.to_string()}).to_string());
							disp.show(&["BIND", "FAILED"]);
						}
					}
					std::thread::sleep(Duration::from_millis(1500));
					tx = start_radio(&timers, &app);
				}
				Action::Probe if mode == Mode::Fly => {
					drop(tx.take());
					let r = bind::probe();
					log::info!("probe: {r}");
					send(&json!({"t": "probe", "r": r}).to_string());
					std::thread::sleep(Duration::from_millis(200));
					tx = start_radio(&timers, &app);
				}
				Action::Reboot(m) => modes::reboot_into(&nvs, m),
				_ => {}
			}
		}
		app.tick(ble.as_ref());

		// raw PPM watch and the bind button (app.tick sends their events to the app)
		ppmwatch::poll();
		button::poll();

		// SIM: run the mixer here (no radio) and feed the gamepad at 100 Hz
		if mode == Mode::Sim && last_sim.elapsed() >= Duration::from_millis(10) {
			let dt_us = last_sim.elapsed().as_micros() as i32;
			last_sim = Instant::now();
			let mut c = [0u16; PPM_MAX_CH];
			let n = ppm::read(&mut c);
			let s = (ppm::fresh() && n >= 4).then(|| [c[0], c[1], c[2], c[3]]);
			mixer::compute(s, true, dt_us, &mut sim_out);
			for (slot, &v) in afhds2a::OUT.iter().zip(&sim_out) {
				slot.store(v, Relaxed);
			}
			let buttons = mixer::with(|m| m.aux.iter().enumerate().fold(0u8, |b, (i, &a)| b | (u8::from(a > 0) << i)))
				.unwrap_or(0);
			if let Some(b) = ble.as_ref() {
				let controls = mixer::with(|m| m.controls).unwrap_or([0, 0, -1000, 0]);
				b.send_gamepad(&gamepad_axes(controls, &sim_out), buttons);
				if last_link_check.elapsed() >= Duration::from_secs(3) {
					last_link_check = Instant::now();
					b.request_fast_links();
				}
			}
		}

		if let Some(r) = sampler.tick() {
			last = r;
			if let Some(f) = flog.as_mut() {
				f.push(r);
			}
		}
		if last_draw.elapsed() >= Duration::from_millis(200) {
			last_draw = Instant::now();
			let ble_on = ble.as_ref().is_some_and(|b| b.connected());
			draw(&mut disp, mode, tx.is_none(), &app, ble_on, &last);
		}
		// SIM: short naps so the gamepad report goes out 10-12 ms apart, not 10-15
		std::thread::sleep(Duration::from_millis(if mode == Mode::Sim { 2 } else { 5 }));
	}
}


// Takes a link sample every flightlog::REC_MS.
struct Sampler {
	boot: Instant,
	t: Instant,
	sent: u32,
	frames: u32,
}


impl Sampler {
	fn new(boot: Instant) -> Self {
		Self { boot, t: Instant::now(), sent: afhds2a::packets_sent(), frames: ppm::frames() }
	}


	fn tick(&mut self) -> Option<Rec> {
		if self.t.elapsed() < Duration::from_millis(flightlog::REC_MS) {
			return None;
		}
		self.t = Instant::now();
		let (s, f) = (afhds2a::packets_sent(), ppm::frames());
		let (gmin, gmax, run) = afhds2a::take_timing();
		let mut inp = [0u16; PPM_MAX_CH];
		ppm::read(&mut inp);
		let clamp = |v: u32| v.min(u32::from(u16::MAX)) as u16;
		let r = Rec {
			t_ms: self.boot.elapsed().as_millis() as u32,
			pkts: clamp(s.wrapping_sub(self.sent)),
			frames: clamp(f.wrapping_sub(self.frames)),
			gap_min: if gmin == u32::MAX { 0 } else { clamp(gmin) },
			gap_max: clamp(gmax),
			run_max: clamp(run),
			flags: if afhds2a::PPM_OK.load(Relaxed) { flightlog::F_PPM_OK } else { 0 }
				| if afhds2a::ARMED.load(Relaxed) { flightlog::F_ARMED } else { 0 },
			inp: [inp[0], inp[1], inp[2], inp[3]],
			out: std::array::from_fn(|i| afhds2a::OUT[i].load(Relaxed)),
		};
		(self.sent, self.frames) = (s, f);
		Some(r)
	}
}


// SIM gamepad axes in the usual gamepad layout, Mode 2 (what SDL, Steam, browsers and Xbox-style
// pads use): left stick X/Y = rudder/throttle, right stick Rx/Ry = aileron/elevator, stick up = low
// end of Y/Ry. Z, Rz, Slider, Dial = CH5..CH8 (switches). The sticks are taken before any wing/tail
// mixing or channel assignment, so every model looks the same to the sim (it does its own mixing)
fn gamepad_axes(controls: [i32; 4], ch_us: &[u16; model::NUM_OUT]) -> [u16; 8] {
	let pm = |x: i32| ((x.clamp(-1000, 1000) + 1000) * 2047 / 2000) as u16;
	let us = |u: u16| pm((i32::from(u) - 1500) * 2);
	let [ail, ele, thr, rud] = controls;
	// positive elevator = stick up, as the app's stick view assumes (not yet checked on the PC)
	[pm(rud), pm(-thr), us(ch_us[4]), pm(ail), pm(-ele), us(ch_us[5]), us(ch_us[6]), us(ch_us[7])]
}


fn mmss(s: i64) -> String {
	let (sign, a) = if s < 0 { ("-", -s) } else { ("", s) };
	format!("{sign}{:02}:{:02}", a / 60 % 100, a % 60)
}


fn draw(disp: &mut Display, mode: Mode, radio_down: bool, app: &App, ble_on: bool, r: &Rec) {
	if let Some(l) = ppmwatch::overlay() {
		disp.show(&[&l[0], &l[1], &l[2], &l[3]]);
		return;
	}
	let fm = mixer::with(|m| m.fm).unwrap_or(0);
	let bt = if ble_on { "B" } else { "" };
	match mode {
		Mode::Fly => {
			if radio_down {
				disp.show(&["FLY", "RADIO", "ERROR"]);
				return;
			}
			let state = if !afhds2a::PPM_OK.load(Relaxed) {
				"NOPPM"
			} else if !afhds2a::ARMED.load(Relaxed) {
				"THR!"
			} else if mixer::with(|m| m.cut_active).unwrap_or(false) {
				"CUT"
			} else if status::RANGE_CHECK.load(Relaxed) {
				"RANGE"
			} else {
				"OK"
			};
			let thr = mixer::throttle_pct();
			let per_s = 1000 / flightlog::REC_MS as u32;
			disp.show(&[
				&format!("{state} FM{} {bt}", fm + 1),
				&format!("T{thr:3}% {}", mmss(app.timer_secs(0))),
				&format!("P{} F{}", u32::from(r.pkts) * per_s, u32::from(r.frames) * per_s),
				&format!("G{}-{}", r.gap_min, r.gap_max),
			]);
		}
		Mode::Sim => disp.show(&[
			"SIM",
			&format!("FM{} {bt}", fm + 1),
			if ble_on { "gamepad on" } else { "pair as" },
			if ble_on { "" } else { "FSi4-TX" },
		]),
		Mode::Config => {
			let pct = status::OTA_PCT.load(Relaxed);
			if pct >= 0 {
				disp.show(&["UPDATE", &format!("{pct}%")]);
				return;
			}
			// split the IP over two lines: "192.168." / "1.123"
			let ip = status::ip();
			let cut = ip.match_indices('.').nth(1).map(|(i, _)| i + 1).unwrap_or(ip.len());
			disp.show(&[&format!("CONFIG {bt}"), &ip[..cut], &ip[cut..], "update rdy"]);
		}
	}
}
