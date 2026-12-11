// AFHDS 2A transmitter. Packet format, timing and command order follow the stock FS-i4
// (captured from U5); the binding (TX ID, RX ID, hop table, hop index offset) comes from the
// active model. Everything time-critical happens inside the packet timer (esp_timer task):
// each packet reads the latest stick frame, runs the mixer and transmits.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU16, AtomicU32, AtomicU8, Ordering::Relaxed};
use std::time::Duration;

use esp_idf_svc::sys;
use esp_idf_svc::timer::{EspTaskTimerService, EspTimer};

use crate::a7105;
use crate::config::*;
use crate::mixer;
use crate::model::{Binding, NUM_OUT};
use crate::ppm;

// The TX strobe goes out this long after the slot's nominal start, on a fixed 3850 us grid.
// Bluetooth interrupts stretch the packet routine from ~540 us to as much as 1280 us, so
// everything is prepared first and the strobe then waits for the grid instant.
const TX_OFFSET_US: u32 = 1500;
const TX_GRID_TOL_US: u32 = 60;
// The Bluetooth controller task is held off for this long before each TX instant
const TX_GUARD_US: i32 = 500;

const SETTINGS_EVERY: u32 = 1313; // packets (~5.05 s), as DIY-Multiprotocol
const FAILSAFE_EVERY: u32 = 1569; // packets (~6.04 s), as DIY-Multiprotocol
const RX_PKT_LEN: usize = 37;

// What the last packet carried (CH1..CH8 us), for the display / app
pub static OUT: [AtomicU16; NUM_OUT] = [const { AtomicU16::new(1500) }; NUM_OUT];
pub static PPM_OK: AtomicBool = AtomicBool::new(false);
// The throttle stick has been raised (throttle lock released) since power-on: the model may have
// flown, so the bind button's 10-press bind is refused until the next power cycle
pub static THROTTLE_USED: AtomicBool = AtomicBool::new(false);
// Throttle is held at the cut value until the stick has been low once (power-on safety)
pub static ARMED: AtomicBool = AtomicBool::new(false);
// Bus self-test result from start-up (errors out of a7105::SELF_TEST_N)
pub static SPI_ERRORS: AtomicU32 = AtomicU32::new(0);
// Receiver-side index of binding.hops[0]
pub static HOP_OFFSET: AtomicU8 = AtomicU8::new(0);
// Sets Multiprotocol's flag byte with the hop index (the stock FS-i4 doesn't). For testing from the app
pub static HOP_FLAG: AtomicBool = AtomicBool::new(false);
static SENT: AtomicU32 = AtomicU32::new(0);
static SETTINGS_SENT: AtomicU32 = AtomicU32::new(0);

// Live RF tuning (applied inside the packet timer without restarting the radio)
static RF_POWER: AtomicU8 = AtomicU8::new(A7105_TX_POWER);
static RANGE_ON: AtomicBool = AtomicBool::new(false);
static PA_MODE: AtomicU8 = AtomicU8::new(a7105::PA_CROSS_WIRED);
static LO_OFFSET: AtomicI32 = AtomicI32::new(0);
static VCO_PER_HOP: AtomicBool = AtomicBool::new(true);
static VCO_BANKS: [AtomicU8; 16] = [const { AtomicU8::new(0x0A) }; 16];

// Model options mirrored for the timer (set via configure)
static TELEMETRY: AtomicBool = AtomicBool::new(false);
static SEND_FAILSAFE: AtomicBool = AtomicBool::new(false);
static SEND_SETTINGS: AtomicBool = AtomicBool::new(true);
static SERVO_HZ: AtomicU16 = AtomicU16::new(50);
static SETTINGS_DUE: AtomicBool = AtomicBool::new(true);
static FAILSAFE_DUE: AtomicBool = AtomicBool::new(false);
static FAILSAFE_US: [AtomicU16; NUM_OUT] = [const { AtomicU16::new(0x0FFF) }; NUM_OUT];

// Receiver telemetry (only with model.telemetry)
pub static RX_VOLT_CV: AtomicU16 = AtomicU16::new(0); // centivolts
pub static RX_RSSI: AtomicI32 = AtomicI32::new(0); // dBm (negative)
pub static RX_LQI: AtomicU16 = AtomicU16::new(0); // % (receiver error-rate sensor)
pub static RX_LAST_MS: AtomicU32 = AtomicU32::new(0);
pub static RX_PACKETS: AtomicU32 = AtomicU32::new(0);

// Timing statistics for the flight log / console (us), reset when read
static LAST_START: AtomicU32 = AtomicU32::new(0);
static MAX_GAP: AtomicU32 = AtomicU32::new(0);
static MIN_GAP: AtomicU32 = AtomicU32::new(u32::MAX);
static MAX_RUN: AtomicU32 = AtomicU32::new(0);
// Link-timing counters for the app's status stream, see LinkTiming
static LATE: AtomicU32 = AtomicU32::new(0);
static SKIPPED: AtomicU32 = AtomicU32::new(0);
static ST_MAX_GAP: AtomicU32 = AtomicU32::new(0);
static ST_MAX_RUN: AtomicU32 = AtomicU32::new(0);
static MIX_BUSY: AtomicU32 = AtomicU32::new(0);
static TX_OFF_GRID: AtomicU32 = AtomicU32::new(0);
static ST_MAX_TX_ERR: AtomicU32 = AtomicU32::new(0);


pub struct Transmitter {
	timer: EspTimer<'static>,
}


// Live RF tuning & VCO calibration state, sent as the reply to the app's rf command
#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct RfState {
	pub power: u8,
	pub pa_mode: u8,
	pub freq_offset: i16,
	pub vco_per_hop: bool,
	pub send_settings: bool,
	pub servo_hz: u16,
	pub settings_sent: u32,
	pub vco_ref: [u8; 4],
	pub vco_banks: [u8; 16],
}


// Packet-timer health for the app's status stream. Totals unless noted
pub struct LinkTiming {
	pub late: u32,        // slots that started > 4.6 ms after the previous one
	pub skipped: u32,     // catch-up slots skipped after a stall
	pub gap_max: u32,     // longest slot interval since the last call, us (want 3850)
	pub run_max: u32,     // longest packet preparation since the last call, us (~550, fine below ~1400)
	pub mix_busy: u32,    // packets that repeated the previous outputs because the mixer was locked
	pub tx_off_grid: u32, // packets that went on air more than TX_GRID_TOL_US off the grid
	pub tx_err_max: u32,  // worst TX instant error against the grid since the last call, us
}


// Live hop-sync tuning (no radio restart, not saved)
pub fn set_hop(offset: Option<u8>, flag: Option<bool>) -> (u8, bool) {
	if let Some(o) = offset {
		HOP_OFFSET.store(o & 15, Relaxed);
	}
	if let Some(f) = flag {
		HOP_FLAG.store(f, Relaxed);
	}
	(HOP_OFFSET.load(Relaxed), HOP_FLAG.load(Relaxed))
}


// Applies radio-wide RF settings live (power 0..=31, pa_mode 0..=2, LO offset -300..=300)
pub fn configure_rf(power: u8, pa_mode: u8, freq_offset: i16, vco_per_hop: bool) {
	RF_POWER.store(power & 0x1F, Relaxed);
	PA_MODE.store(pa_mode.min(a7105::PA_STOCK_REGS), Relaxed);
	LO_OFFSET.store(i32::from(freq_offset.clamp(-300, 300)), Relaxed);
	VCO_PER_HOP.store(vco_per_hop, Relaxed);
}


pub fn rf_state() -> RfState {
	RfState {
		power: RF_POWER.load(Relaxed),
		pa_mode: PA_MODE.load(Relaxed),
		freq_offset: LO_OFFSET.load(Relaxed) as i16,
		vco_per_hop: VCO_PER_HOP.load(Relaxed),
		send_settings: SEND_SETTINGS.load(Relaxed),
		servo_hz: SERVO_HZ.load(Relaxed),
		settings_sent: SETTINGS_SENT.load(Relaxed),
		vco_ref: a7105::vco_cal_ref(),
		vco_banks: std::array::from_fn(|i| VCO_BANKS[i].load(Relaxed)),
	}
}


pub fn packets_sent() -> u32 {
	SENT.load(Relaxed)
}


pub fn link_timing() -> LinkTiming {
	LinkTiming {
		late: LATE.load(Relaxed),
		skipped: SKIPPED.load(Relaxed),
		gap_max: ST_MAX_GAP.swap(0, Relaxed),
		run_max: ST_MAX_RUN.swap(0, Relaxed),
		mix_busy: MIX_BUSY.load(Relaxed),
		tx_off_grid: TX_OFF_GRID.load(Relaxed),
		tx_err_max: ST_MAX_TX_ERR.swap(0, Relaxed),
	}
}


// (min interval, max interval, max time in the packet routine) since the last call, in us
pub fn take_timing() -> (u32, u32, u32) {
	(MIN_GAP.swap(u32::MAX, Relaxed), MAX_GAP.swap(0, Relaxed), MAX_RUN.swap(0, Relaxed))
}


// Low power for range checks (applied between packets)
pub fn set_range_check(on: bool) {
	RANGE_ON.store(on, Relaxed);
}


// Mirrors the model options the packet timer needs
pub fn configure(telemetry: bool, send_failsafe: bool, send_settings: bool, servo_hz: u16, failsafe: [u16; NUM_OUT]) {
	TELEMETRY.store(telemetry, Relaxed);
	SEND_FAILSAFE.store(send_failsafe, Relaxed);
	SEND_SETTINGS.store(send_settings, Relaxed);
	let hz = servo_hz.clamp(50, 400);
	if SERVO_HZ.swap(hz, Relaxed) != hz || send_settings {
		SETTINGS_DUE.store(true, Relaxed);
	}
	for (s, v) in FAILSAFE_US.iter().zip(failsafe) {
		s.store(v, Relaxed);
	}
}


fn now_us() -> u32 {
	unsafe { sys::esp_timer_get_time() as u32 }
}


// Latest raw sticks (None if the stock PPM is lost) and the power-on throttle lock
fn sticks() -> (Option<[u16; 4]>, bool) {
	let mut c = [0u16; PPM_MAX_CH];
	let n = ppm::read(&mut c);
	let ok = ppm::fresh() && n >= 4;
	PPM_OK.store(ok, Relaxed);
	if !ARMED.load(Relaxed) && ok && c[CH_THR] < THROTTLE_SAFE_MAX {
		ARMED.store(true, Relaxed);
	}
	if ARMED.load(Relaxed) && ok && c[CH_THR] >= THROTTLE_SAFE_MAX {
		THROTTLE_USED.store(true, Relaxed);
	}
	(ok.then(|| [c[0], c[1], c[2], c[3]]), ARMED.load(Relaxed))
}


fn put_channels(pkt: &mut [u8; 39], ch: &[u16; 14]) {
	for (i, &v) in ch.iter().enumerate() {
		pkt[10 + 2 * i] = v as u8;
		pkt[11 + 2 * i] = ((v >> 8) & 0x0F) as u8;
	}
	pkt[38] = 0x00;
}


// AFHDS 2A settings packet (0xAA, PWM + iBUS, servo_hz 50..=400), as DIY-Multiprotocol
// AFHDS2A_PACKET_SETTINGS and OpenI6X
fn put_settings(pkt: &mut [u8; 39], servo_hz: u16) {
	let hz = servo_hz.clamp(50, 400);
	pkt[1] = 0xAA;
	pkt[10] = 0xFD;
	pkt[11] = 0xFF;
	pkt[12] = hz as u8;
	pkt[13] = (hz >> 8) as u8;
	pkt[14] = 0x00; // PWM output (0x01 = PPM)
	pkt[15] = 0x00;
	pkt[16..38].fill(0xFF);
	pkt[19] = 0x05;
	pkt[20] = 0xDC;
	pkt[21] = 0x05;
	pkt[22] = 0xDE; // iBUS (0xDD = SBUS)
	pkt[38] = 0x00;
}


fn parse_telemetry(p: &[u8; RX_PKT_LEN], tx_id: &[u8; 4]) {
	if p[0] != 0xAA || &p[1..5] != tx_id {
		return;
	}
	if p[9] == 0xFC {
		SETTINGS_DUE.store(true, Relaxed); // RX is asking for settings
		return;
	}
	if p[9] == 0xFD {
		if SEND_FAILSAFE.load(Relaxed) {
			FAILSAFE_DUE.store(true, Relaxed); // RX is asking for failsafe / config echo
		}
		return;
	}
	RX_PACKETS.fetch_add(1, Relaxed);
	RX_LAST_MS.store((unsafe { sys::esp_timer_get_time() } / 1000) as u32, Relaxed); // full clock, as app.rs reads it
	for s in 0..7 {
		let i = 9 + 4 * s;
		let val = u16::from_le_bytes([p[i + 2], p[i + 3]]);
		match p[i] {
			0x00 => RX_VOLT_CV.store(val, Relaxed),               // RX voltage, 0.01 V
			0xFC => RX_RSSI.store(-i32::from(p[i + 2]), Relaxed), // RX RSSI
			0xFE => {
				if p[i + 2] <= 100 {
					RX_LQI.store(u16::from(p[i + 2]), Relaxed) // "error rate" sensor = link quality %
				}
			}
			0xFF => break,
			_ => {}
		}
	}
}


impl Transmitter {
	// Inits the A7105 and starts sending a packet every 3850 us. Dropping it stops the timer
	pub fn start(timers: &EspTaskTimerService, b: &Binding) -> anyhow::Result<Self> {
		let init_power = if RANGE_ON.load(Relaxed) { A7105_RANGE_POWER } else { RF_POWER.load(Relaxed) };
		let init_pa = PA_MODE.load(Relaxed);
		let init_lo = LO_OFFSET.load(Relaxed) as i16;
		let errs = a7105::begin_with(init_power, init_pa, init_lo).map_err(|e| anyhow::anyhow!("A7105: {e:?}"))?;
		SPI_ERRORS.store(errs, Relaxed);
		log::info!("A7105 bus self-test: {errs}/{} errors", a7105::SELF_TEST_N);
		let vco_banks = a7105::calibrate_vco_hops(&b.hops).map_err(|e| anyhow::anyhow!("A7105 VCO: {e:?}"))?;
		for (slot, &vb) in VCO_BANKS.iter().zip(&vco_banks) {
			slot.store(vb, Relaxed);
		}
		log::info!("A7105 VCO hop banks: {:02X?}", vco_banks);
		HOP_OFFSET.store(b.hop_offset & 15, Relaxed);
		SETTINGS_DUE.store(true, Relaxed);
		LAST_START.store(0, Relaxed); // the outage before a restart is not a late packet

		let tx_id = b.tx_id;
		let hops = b.hops;
		// [0] = FIFO register address (0x05), [1..39] = 38-byte AFHDS 2A packet (last byte 0)
		let mut pkt = [0u8; 39];
		pkt[0] = 0x05;
		pkt[2..6].copy_from_slice(&b.tx_id);
		pkt[6..10].copy_from_slice(&b.rx_id);
		let mut hop = 0usize;
		let mut cur_vco = if VCO_PER_HOP.load(Relaxed) { vco_banks[0] } else { 0x0A };
		a7105::write_reg(0x25, cur_vco);
		let mut cur_power = init_power;
		let mut cur_pa = init_pa;
		let mut cur_lo = init_lo;
		let mut last_tx: u32 = 0;
		// Nominal start of the current slot: the first callback anchors it, then exactly one
		// period per callback (esp_timer's alarms are an exact grid, only our start jitters)
		let mut sched: u32 = 0;
		let mut anchored = false;
		let mut count: u32 = 0;
		let mut outs = [1500u16; NUM_OUT];
		let mut rx = [0u8; RX_PKT_LEN];
		let mut in_rx = false;

		let timer = timers.timer(move || {
			let start = now_us();
			let last = LAST_START.swap(start, Relaxed);
			if last != 0 {
				let gap = start.wrapping_sub(last);
				MAX_GAP.fetch_max(gap, Relaxed);
				MIN_GAP.fetch_min(gap, Relaxed);
				ST_MAX_GAP.fetch_max(gap, Relaxed);
				if gap > 4600 {
					LATE.fetch_add(1, Relaxed);
				}
			}
			// The grid follows the earliest start seen (callbacks only ever run late). One late
			// start kept as the anchor would push every strobe into the next slot's skip window
			sched = sched.wrapping_add(AFHDS2A_PERIOD_US as u32);
			if !anchored || (start.wrapping_sub(sched) as i32) < 0 {
				sched = start;
				anchored = true;
			}
			// After a stall esp_timer fires missed slots back to back. A packet is on air for up
			// to ~1.5 ms, so skip slots starting within 1.8 ms of the last strobe
			if last_tx != 0 && start.wrapping_sub(last_tx) < 1800 {
				SKIPPED.fetch_add(1, Relaxed);
				hop = (hop + 1) & 15;
				return;
			}

			// Telemetry: did the receiver answer during the last RX window?
			let want_pa = PA_MODE.load(Relaxed);
			if in_rx {
				let mode = a7105::read_reg(0x00);
				if mode & 0x01 == 0 && mode & (1 << 5) == 0 {
					a7105::read_fifo(&mut rx); // RX done, CRC ok
					parse_telemetry(&rx, &tx_id);
				}
				a7105::strobe(a7105::STROBE_STANDBY);
				a7105::set_txrx_mode(true, want_pa);
				cur_pa = want_pa;
				in_rx = false;
			} else {
				// STANDBY before changing frequency / RF registers, as Multiprotocol's A7105_WriteData
				a7105::strobe(a7105::STROBE_STANDBY);
				if want_pa != cur_pa {
					a7105::set_txrx_mode(true, want_pa);
					cur_pa = want_pa;
				}
			}

			let want_power = if RANGE_ON.load(Relaxed) { A7105_RANGE_POWER } else { RF_POWER.load(Relaxed) };
			if want_power != cur_power {
				a7105::set_power(want_power);
				cur_power = want_power;
			}
			let want_lo = LO_OFFSET.load(Relaxed) as i16;
			if want_lo != cur_lo {
				a7105::set_lo_freq_offset(want_lo);
				cur_lo = want_lo;
			}

			let (s, armed) = sticks();
			if !mixer::compute(s, armed, AFHDS2A_PERIOD_US as i32, &mut outs) {
				MIX_BUSY.fetch_add(1, Relaxed);
			}
			for (slot, &v) in OUT.iter().zip(&outs) {
				slot.store(v, Relaxed);
			}

			count = count.wrapping_add(1);
			let want_settings = SEND_SETTINGS.load(Relaxed)
				&& (SETTINGS_DUE.swap(false, Relaxed) || count % SETTINGS_EVERY == 0);
			let want_failsafe = !want_settings
				&& SEND_FAILSAFE.load(Relaxed)
				&& (FAILSAFE_DUE.swap(false, Relaxed) || count % FAILSAFE_EVERY == 0);

			if want_settings {
				put_settings(&mut pkt, SERVO_HZ.load(Relaxed));
				SETTINGS_SENT.fetch_add(1, Relaxed);
			} else if want_failsafe {
				// failsafe packet: 12-bit us, 0x0FFF = hold, on air as FF 0F. DIY-Multiprotocol's
				// AFHDS2A_PACKET_FAILSAFE does exactly this (val = 0x0FFF, high byte & 0x0F), not FF FF
				pkt[1] = 0x56;
				let mut ch = [0x0FFF; 14];
				for (c, f) in ch.iter_mut().zip(FAILSAFE_US.iter()) {
					*c = f.load(Relaxed) & 0x0FFF;
				}
				put_channels(&mut pkt, &ch);
			} else {
				pkt[1] = 0x58; // sticks packet
				let mut ch = [1500u16; 14];
				ch[..NUM_OUT].copy_from_slice(&outs);
				put_channels(&mut pkt, &ch);
				// next hop index (receiver numbering) in CH13's high nibble (payload byte 34)
				let next = (hop as u8 + HOP_OFFSET.load(Relaxed) + 1) & 15;
				pkt[35] = (pkt[35] & 0x0F) | (next << 4);
				if HOP_FLAG.load(Relaxed) {
					pkt[37] |= if next != 0 { 0x80 } else { 0x90 }; // payload[36], as Multiprotocol
				}
			}

			// Write FIFO, set VCO bank (if changed) & hop channel, then strobe TX
			a7105::xfer(&[a7105::STROBE_RST_WRPTR]);
			let vb = if VCO_PER_HOP.load(Relaxed) { vco_banks[hop] } else { 0x0A };
			if vb != cur_vco {
				a7105::xfer(&[0x25, vb]);
				cur_vco = vb;
			}
			a7105::xfer(&[0x0F, hops[hop]]);
			a7105::xfer(&pkt);
			// Everything is loaded: strobe TX at the grid instant. With telemetry it goes out
			// at once instead (the receive window needs the time after the packet)
			let prep = now_us().wrapping_sub(start);
			MAX_RUN.fetch_max(prep, Relaxed);
			ST_MAX_RUN.fetch_max(prep, Relaxed);
			let due = if TELEMETRY.load(Relaxed) { sched } else { sched.wrapping_add(TX_OFFSET_US) };
			// (wrapping difference as i32: negative = the instant has passed)
			let left = |t: u32| due.wrapping_sub(t) as i32;
			while left(now_us()) > TX_GUARD_US {}
			// Final approach above the Bluetooth controller task so it can't start a burst
			// across the TX instant, then the last few us with interrupts off
			let prio = unsafe { sys::uxTaskPriorityGet(core::ptr::null_mut()) };
			unsafe { sys::vTaskPrioritySet(core::ptr::null_mut(), sys::configMAX_PRIORITIES - 1) };
			while left(now_us()) > 40 {}
			unsafe { sys::vPortEnterCritical() };
			while left(now_us()) > 0 {}
			let t_tx = now_us();
			a7105::xfer(&[a7105::STROBE_TX]);
			unsafe { sys::vPortExitCritical() };
			unsafe { sys::vTaskPrioritySet(core::ptr::null_mut(), prio) };
			last_tx = t_tx;
			if !TELEMETRY.load(Relaxed) {
				let err = t_tx.wrapping_sub(due);
				ST_MAX_TX_ERR.fetch_max(err, Relaxed);
				if err > TX_GRID_TOL_US {
					TX_OFF_GRID.fetch_add(1, Relaxed);
				}
			}
			hop = (hop + 1) & 15;
			SENT.fetch_add(1, Relaxed);

			if TELEMETRY.load(Relaxed) {
				// wait for the packet to leave (TRER clears), then listen on the same channel
				let t0 = now_us();
				// (a packet stays on air up to ~1.5 ms on this module; RX earlier truncates it)
				while a7105::read_reg(0x00) & 0x01 != 0 && now_us().wrapping_sub(t0) < 2000 {}
				a7105::set_txrx_mode(false, cur_pa);
				a7105::strobe(a7105::STROBE_RX);
				in_rx = true;
			}
		})?;
		timer.every(Duration::from_micros(AFHDS2A_PERIOD_US))?;
		Ok(Self { timer })
	}
}


impl Drop for Transmitter {
	fn drop(&mut self) {
		let _ = self.timer.cancel();
		std::thread::sleep(Duration::from_millis(5)); // let an in-flight packet finish
		a7105::strobe(a7105::STROBE_STANDBY);
		a7105::set_txrx_mode(true, PA_MODE.load(Relaxed));
	}
}
