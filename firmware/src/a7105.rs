// Bit-banged 3-wire SPI driver for the A7105 on the FS-HF030B module. Writes the ESP32-C3 GPIO
// set/clear registers directly, so a full 38-byte packet takes ~0.1-0.2 ms.

use core::ptr::{read_volatile, write_volatile};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use esp_idf_svc::sys;

use crate::config::*;

// Last VCO calibration reads from begin, packed: [ch00, ch50, chA0, fallback]
static VCO_CAL_REF: AtomicU32 = AtomicU32::new(0);

// Front-end PA/LNA switch wiring mode (regs 0x0B GIO1 / 0x0C GIO2)
pub const PA_CROSS_WIRED: u8 = 0; // Multiprotocol XL7105-D03 (TX: 33/31, RX: 31/33)
pub const PA_NORMAL: u8 = 1; // Non-cross-wired PA/LNA (TX: 31/33, RX: 33/31)
pub const PA_STOCK_REGS: u8 = 2; // Stock AFHDS2A_A7105_regs default (01/3C)


pub fn vco_cal_ref() -> [u8; 4] {
	VCO_CAL_REF.load(Relaxed).to_le_bytes()
}

// ESP32-C3 GPIO register block
const GPIO_BASE: usize = 0x6000_4000;
const OUT_W1TS: *mut u32 = (GPIO_BASE + 0x08) as *mut u32;
const OUT_W1TC: *mut u32 = (GPIO_BASE + 0x0C) as *mut u32;
const ENABLE_W1TS: *mut u32 = (GPIO_BASE + 0x24) as *mut u32;
const ENABLE_W1TC: *mut u32 = (GPIO_BASE + 0x28) as *mut u32;
const IN: *const u32 = (GPIO_BASE + 0x3C) as *const u32;

const M_CS: u32 = 1 << PIN_A7105_SCS;
const M_SCK: u32 = 1 << PIN_A7105_SCK;
const M_SD: u32 = 1 << PIN_A7105_SDIO;

pub const STROBE_SLEEP: u8 = 0x80;
pub const STROBE_STANDBY: u8 = 0xA0;
pub const STROBE_RX: u8 = 0xC0;
pub const STROBE_TX: u8 = 0xD0;
pub const STROBE_RST_WRPTR: u8 = 0xE0;
pub const STROBE_RST_RDPTR: u8 = 0xF0;

// Bus self-test rounds at start-up
pub const SELF_TEST_N: u32 = 300;
// Reads per clock phase. A GPIO register read takes 50-100 ns, so this gives a 0.5-1 MHz bus,
// slow enough for the hand-soldered wires (the A7105 itself could go to 10 MHz)
const SPI_DELAY_READS: u32 = 8;

// A7105 register values for AFHDS 2A, from DIY-Multiprotocol (GPL-3) AFHDS2A_A7105_regs. 0xFF = don't write
const REGS: [u8; 0x32] = [
	0xFF, 0x42 | (1 << 5), 0x00, 0x25, 0x00, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x01, 0x3c, 0x05, 0x00, 0x50,
	0x9e, 0x4b, 0x00, 0x02, 0x16, 0x2b, 0x12, 0x4f, 0x62, 0x80, 0xFF, 0xFF, 0x2a, 0x32, 0xc3, 0x1f,
	0x1e, 0xFF, 0x00, 0xFF, 0x00, 0x00, 0x3b, 0x00, 0x17, 0x47, 0x80, 0x03, 0x01, 0x45, 0x18, 0x00,
	0x01, 0x0f,
];
const AFHDS2A_A7105_ID: [u8; 4] = [0x54, 0x75, 0xC5, 0x2A];


#[derive(Debug)]
#[allow(dead_code)] // fields are shown via Debug in error messages
pub enum Error {
	NoResponse([u8; 4]),
	CalibrationTimeout(&'static str),
}


#[inline(always)]
fn hi(m: u32) {
	unsafe { write_volatile(OUT_W1TS, m) }
}


#[inline(always)]
fn lo(m: u32) {
	unsafe { write_volatile(OUT_W1TC, m) }
}


#[inline(always)]
fn input() -> u32 {
	unsafe { read_volatile(IN) }
}


#[inline(always)]
fn dly() {
	for _ in 0..SPI_DELAY_READS {
		let _ = input();
	}
}


#[inline(always)]
fn wbyte(b: u8) {
	for i in (0..8).rev() {
		lo(M_SCK);
		if b & (1 << i) != 0 {
			hi(M_SD)
		} else {
			lo(M_SD)
		}
		dly();
		hi(M_SCK); // A7105 samples SDIO on the rising edge
		dly();
	}
	lo(M_SCK);
}


fn rbyte() -> u8 {
	unsafe { write_volatile(ENABLE_W1TC, M_SD) }; // release SDIO, the A7105 drives it
	let mut r = 0u8;
	for _ in 0..8 {
		dly();
		r = (r << 1) | u8::from(input() & M_SD != 0);
		hi(M_SCK);
		dly();
		lo(M_SCK);
	}
	unsafe { write_volatile(ENABLE_W1TS, M_SD) };
	r
}


// One CS-framed write (the fast path used for every packet).
pub fn xfer(buf: &[u8]) {
	lo(M_CS);
	dly();
	for &b in buf {
		wbyte(b);
	}
	dly();
	hi(M_CS);
	dly();
}


pub fn write_reg(addr: u8, val: u8) {
	xfer(&[addr & 0x3F, val]);
}


pub fn read_reg(addr: u8) -> u8 {
	lo(M_CS);
	dly();
	wbyte(0x40 | (addr & 0x3F));
	let v = rbyte();
	hi(M_CS);
	dly();
	v
}


pub fn strobe(cmd: u8) {
	xfer(&[cmd]);
}


// Reads out.len() bytes from the RX FIFO
pub fn read_fifo(out: &mut [u8]) {
	strobe(STROBE_RST_RDPTR);
	lo(M_CS);
	dly();
	wbyte(0x40 | 0x05);
	for b in out.iter_mut() {
		*b = rbyte();
	}
	hi(M_CS);
	dly();
}


// Routes the module's front end for TX (true) or RX (false) with the given PA wiring mode
pub fn set_txrx_mode(tx: bool, pa_mode: u8) {
	let (g1, g2) = match pa_mode {
		PA_NORMAL => if tx { (0x31, 0x33) } else { (0x33, 0x31) },
		PA_STOCK_REGS => (0x01, 0x3C),
		_ => if tx { (0x33, 0x31) } else { (0x31, 0x33) }, // PA_CROSS_WIRED
	};
	write_reg(0x0B, g1);
	write_reg(0x0C, g2);
}


// Disable external PA/LNA (near-range bind RX to avoid front-end swamping).
pub fn set_txrx_off(pa_mode: u8) {
	let (g1, g2) = match pa_mode {
		PA_STOCK_REGS => (0x01, 0x3C),
		_ => (0x33, 0x33),
	};
	write_reg(0x0B, g1);
	write_reg(0x0C, g2);
}


// Default front-end routing (Multiprotocol XL7105-D03 polarity)
pub fn set_txrx(tx: bool) {
	set_txrx_mode(tx, PA_CROSS_WIRED);
}


// Fine-tunes the LO base frequency (regs 0x11..0x13) like DIY-Multiprotocol's
// A7105_AdjustLOBaseFreq. offset is -300..=300, ~1 kHz/step, 0 = nominal 0x4B/0x0002
pub fn set_lo_freq_offset(offset: i16) {
	let adj = i32::from(offset.clamp(-300, 300) + 1) << 1;
	let (bip, bfp): (u8, u16) = if adj < 0 {
		(0x4A, (0xFFFF + adj) as u16)
	} else {
		(0x4B, adj as u16)
	};
	write_reg(0x11, bip);
	write_reg(0x12, (bfp >> 8) as u8);
	write_reg(0x13, bfp as u8);
}


pub fn set_power(val: u8) {
	write_reg(0x28, val);
}


pub fn read_id() -> [u8; 4] {
	lo(M_CS);
	dly();
	wbyte(0x46);
	let id = [rbyte(), rbyte(), rbyte(), rbyte()];
	hi(M_CS);
	dly();
	id
}


// Bus check: writes/reads back the 4-byte ID register n times with changing patterns and
// returns the number of mismatches (0 = clean wiring/timing)
pub fn self_test(n: u32) -> u32 {
	let mut errors = 0;
	let mut x: u32 = 0x1234_5678;
	for _ in 0..n {
		x ^= x << 13;
		x ^= x >> 17;
		x ^= x << 5; // xorshift: varied bit patterns incl. long runs
		let pat = x.to_le_bytes();
		xfer(&[0x06, pat[0], pat[1], pat[2], pat[3]]);
		if read_id() != pat {
			errors += 1;
		}
	}
	errors
}


fn wait_cal(what: &'static str) -> Result<(), Error> {
	for _ in 0..100 {
		if read_reg(0x02) == 0 {
			return Ok(());
		}
		std::thread::sleep(std::time::Duration::from_millis(1));
	}
	Err(Error::CalibrationTimeout(what))
}


fn init_pins() {
	let cfg = sys::gpio_config_t {
		pin_bit_mask: u64::from(M_CS | M_SCK | M_SD),
		mode: sys::gpio_mode_t_GPIO_MODE_INPUT_OUTPUT, // SDIO must be readable when released
		pull_up_en: sys::gpio_pullup_t_GPIO_PULLUP_DISABLE,
		pull_down_en: sys::gpio_pulldown_t_GPIO_PULLDOWN_DISABLE,
		intr_type: sys::gpio_int_type_t_GPIO_INTR_DISABLE,
		..Default::default()
	};
	unsafe { sys::gpio_config(&cfg) };
	hi(M_CS);
	lo(M_SCK);
	lo(M_SD);
}


// SIM / CONFIG: the radio is not used. External PA/LNA off and the chip in sleep mode, its
// lowest-current state (left as-is it idles in standby with the front end on)
pub fn power_down() {
	init_pins();
	set_txrx_off(PA_CROSS_WIRED);
	strobe(STROBE_SLEEP);
}


pub fn begin(tx_power: u8) -> Result<u32, Error> {
	begin_with(tx_power, PA_CROSS_WIRED, 0)
}


// Configures the pins, resets, loads the AFHDS 2A register set, calibrates and sets TX power.
// Returns the bus self-test error count (out of SELF_TEST_N)
pub fn begin_with(tx_power: u8, pa_mode: u8, freq_offset: i16) -> Result<u32, Error> {
	init_pins();
	// wake it in case SIM/CONFIG put it to sleep before a software restart (no power cycle)
	strobe(STROBE_STANDBY);
	std::thread::sleep(std::time::Duration::from_millis(5));
	write_reg(0x00, 0x00); // software reset
	std::thread::sleep(std::time::Duration::from_millis(10));
	let mut b = [0x06u8, 0, 0, 0, 0];
	b[1..].copy_from_slice(&AFHDS2A_A7105_ID);
	xfer(&b);
	let id = read_id();
	if id != AFHDS2A_A7105_ID {
		return Err(Error::NoResponse(id));
	}
	let spi_errors = self_test(SELF_TEST_N);
	xfer(&b); // restore the AFHDS 2A ID code

	for (i, &v) in REGS.iter().enumerate() {
		if v != 0xFF {
			write_reg(i as u8, v);
		}
	}
	set_lo_freq_offset(freq_offset);
	strobe(STROBE_STANDBY);

	write_reg(0x02, 1); // IF filter bank calibration
	wait_cal("IF filter")?;
	write_reg(0x24, 0x13); // VCO current calibration
	write_reg(0x26, 0x3B); // VCO bank calibration
	let vb_lo = calibrate_vco_channel(0x00, "VCO ch 0x00")?;
	let vb_mid = calibrate_vco_channel(0x50, "VCO ch 0x50")?;
	let vb_hi = calibrate_vco_channel(0xA0, "VCO ch 0xA0")?;
	// Use this chip's actual mid-band VCO bank by default
	let fallback = manual_bank(vb_mid).unwrap_or(0x0A);
	VCO_CAL_REF.store(u32::from_le_bytes([vb_lo, vb_mid, vb_hi, fallback]), Relaxed);
	write_reg(0x25, fallback);
	log::info!(
		"A7105 VCO cal: ch00={vb_lo:02X} ch50={vb_mid:02X} chA0={vb_hi:02X} -> default {fallback:02X} (pa={pa_mode}, lo={freq_offset})"
	);

	set_txrx_mode(true, pa_mode);
	set_power(tx_power);
	strobe(STROBE_STANDBY);
	Ok(spi_errors)
}


// Reg 0x25 value that selects a calibrated bank by hand (MVBS=1), None if the calibration failed
fn manual_bank(cal: u8) -> Option<u8> {
	(cal & 0x08 == 0).then_some(0x08 | (cal & 0x07))
}


fn calibrate_vco_channel(ch: u8, what: &'static str) -> Result<u8, Error> {
	strobe(STROBE_STANDBY);
	write_reg(0x25, 0x00); // MVBS=0: auto VCO bank calibration
	write_reg(0x0F, ch);
	write_reg(0x02, 2);
	wait_cal(what)?;
	Ok(read_reg(0x25))
}


// Calibrates the VCO bank for each hop channel once at startup and returns the reg 0x25 value
// for every hop, which keeps each channel centred in its bank
pub fn calibrate_vco_hops(hops: &[u8; 16]) -> Result<[u8; 16], Error> {
	let fallback = manual_bank(calibrate_vco_channel(0x50, "VCO mid")?).unwrap_or(0x0A);
	let mut banks = [fallback; 16];
	for (slot, &ch) in banks.iter_mut().zip(hops.iter()) {
		let r = calibrate_vco_channel(ch, "VCO hop")?;
		match manual_bank(r) {
			Some(b) => *slot = b,
			None => log::warn!("A7105 VCO cal failed on ch {ch:02X} (0x25={r:02X}), using {fallback:02X}"),
		}
	}
	write_reg(0x25, banks[0]);
	strobe(STROBE_STANDBY);
	Ok(banks)
}
