// Stock main-MCU PPM on GPIO3 (idle HIGH, ~400 us LOW separator pulses), captured by the
// ESP32-C3 hardware RMT RX peripheral: it timestamps every edge itself and raises one interrupt
// per frame, so pulse widths are unaffected by BLE interrupts or CPU load.

use core::ffi::c_void;
use core::mem::size_of;
use core::ptr;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicUsize, Ordering::*};

use esp_idf_svc::sys;

use crate::config::*;

static LAST: [AtomicU16; PPM_MAX_CH] = [const { AtomicU16::new(0) }; PPM_MAX_CH];
static COUNT: AtomicUsize = AtomicUsize::new(0);
// Seqlock: incremented before and after publishing a frame (odd = being written)
static SEQ: AtomicU32 = AtomicU32::new(0);
static FRAMES: AtomicU32 = AtomicU32::new(0);
static LAST_FRAME_MS: AtomicU32 = AtomicU32::new(0);
// Diagnostics for the app's status stream
// frames dropped (too few channels, bad pulse, misaligned, odd count), not those the bind button cut
static BAD: AtomicU32 = AtomicU32::new(0);
static CUT: AtomicBool = AtomicBool::new(false); // the previous frame ended LOW (button went down)
static ODD: AtomicU32 = AtomicU32::new(0); // frames whose channel count differs from the established one
static PULSE_REJ: AtomicU32 = AtomicU32::new(0); // frames dropped for a channel interval outside 500..=2500 us
static MAX_IV: AtomicU32 = AtomicU32::new(0); // longest time between published frames (us)
static LAST_PUB: AtomicU32 = AtomicU32::new(0);
// A different channel count is only taken over after this many consecutive frames with it
const COUNT_CHANGE_FRAMES: u32 = 4;
static ODD_N: AtomicUsize = AtomicUsize::new(0);
static ODD_RUN: AtomicU32 = AtomicU32::new(0);

// Enough symbols for up to PPM_MAX_CH channels plus trailing separator and slack.
const RMT_BUF_LEN: usize = 32;
static mut RMT_BUF: [sys::rmt_symbol_word_t; RMT_BUF_LEN] = [sys::rmt_symbol_word_t { val: 0 }; RMT_BUF_LEN];

// Glitch filter 2 us, idle threshold PPM_SYNC_US (ends the frame inside the sync gap)
static mut RMT_RX_CFG: sys::rmt_receive_config_t = sys::rmt_receive_config_t {
	signal_range_min_ns: 2_000,
	signal_range_max_ns: PPM_SYNC_US * 1_000,
	flags: sys::rmt_receive_config_t_extra_rmt_receive_flags {
		_bitfield_align_1: [],
		_bitfield_1: sys::__BindgenBitfieldUnit::new([0]),
		__bindgen_padding_0: [0; 3],
	},
};


// Called from the RMT RX ISR once per complete PPM frame (line stayed HIGH >= PPM_SYNC_US).
unsafe extern "C" fn on_recv_done(
	channel: sys::rmt_channel_handle_t,
	edata: *const sys::rmt_rx_done_event_data_t,
	_: *mut c_void,
) -> bool {
	let data = &*edata;
	let syms = core::slice::from_raw_parts(data.received_symbols, data.num_symbols);
	crate::ppmwatch::isr_frame(syms); // raw shape, before any filtering

	let mut work = [0u16; PPM_MAX_CH];
	let mut n = 0usize;
	let mut misaligned = false;
	// A good frame ends with the separator and HIGH idle (d1 == 0). Ending LOW instead (last
	// symbol d0 == 0) means the bind button cut it: the last channel is short
	let cut = syms.last().is_some_and(|s| s.val & 0x7FFF == 0);

	for sym in syms {
		let w = sym.val;
		let d0 = w & 0x7FFF;
		let l0 = (w >> 15) & 1;
		let d1 = (w >> 16) & 0x7FFF;
		let l1 = (w >> 31) & 1;

		// Every aligned symbol starts with the LOW separator. If RMT was armed mid-separator
		// this is a partial frame: drop it, the re-armed receive catches the next one cleanly
		if l0 != 0 {
			misaligned = true;
			break;
		}
		if d0 == 0 || d1 == 0 {
			break;
		}
		if l1 != 1 {
			misaligned = true;
			break;
		}
		let dt = d0 + d1;
		if (500..=2500).contains(&dt) {
			// channels beyond PPM_MAX_CH are ignored
			if n < PPM_MAX_CH {
				work[n] = dt as u16;
				n += 1;
			}
		} else {
			// A disturbed frame. Skipping just this pulse would shift every later channel down
			// by one (a servo jump), so drop the frame and keep the previous one
			// (not counted when the button cut the frame: that pulse is the cut itself)
			if !cut {
				PULSE_REJ.fetch_add(1, Relaxed);
			}
			misaligned = true;
			break;
		}
	}

	misaligned |= cut;
	// The frame after a cut one starts mid-frame at the release: neither says the PPM line is disturbed
	let by_button = CUT.swap(cut, Relaxed) || cut;

	// A glitch inside a channel splits it in two valid-looking pulses (4 -> 5 channels, later
	// ones shifted), so a new channel count is only accepted once it has repeated
	// (consecutively: any other frame, dropped ones too, starts the run again)
	let mut count_ok = true;
	if !misaligned && n >= 4 && FRAMES.load(Relaxed) > 0 && n != COUNT.load(Relaxed) {
		ODD.fetch_add(1, Relaxed);
		if ODD_N.swap(n, Relaxed) == n {
			count_ok = ODD_RUN.fetch_add(1, Relaxed) + 1 >= COUNT_CHANGE_FRAMES;
		} else {
			ODD_RUN.store(1, Relaxed);
			count_ok = false;
		}
	} else {
		ODD_N.store(0, Relaxed);
		ODD_RUN.store(0, Relaxed);
	}
	if !misaligned && n >= 4 && count_ok {
		ODD_N.store(0, Relaxed);
		ODD_RUN.store(0, Relaxed);
		let now64 = sys::esp_timer_get_time();
		let now = (now64 as u32) | 1;
		let lp = LAST_PUB.swap(now, Relaxed);
		if lp != 0 {
			MAX_IV.fetch_max(now.wrapping_sub(lp), Relaxed);
		}
		SEQ.fetch_add(1, Release);
		for i in 0..n {
			LAST[i].store(work[i], Relaxed);
		}
		COUNT.store(n, Relaxed);
		SEQ.fetch_add(1, Release);
		FRAMES.fetch_add(1, Relaxed);
		LAST_FRAME_MS.store((now64 / 1000) as u32, Relaxed);
	} else if !by_button {
		BAD.fetch_add(1, Relaxed);
	}

	// Re-arm immediately during the ~7.5 ms remaining of the sync gap.
	let _ = sys::rmt_receive(
		channel,
		ptr::addr_of_mut!(RMT_BUF) as *mut c_void,
		RMT_BUF_LEN * size_of::<sys::rmt_symbol_word_t>(),
		ptr::addr_of!(RMT_RX_CFG),
	);
	false
}


// Samples the bind button in every mode, so a stalled main loop can't miss a press.
unsafe extern "C" fn sample_button(_: *mut c_void) {
	button_held();
}


pub fn begin() -> anyhow::Result<()> {
	unsafe {
		let cfg = sys::rmt_rx_channel_config_t {
			gpio_num: PIN_PPM_IN,
			clk_src: sys::soc_periph_rmt_clk_src_t_RMT_CLK_SRC_DEFAULT,
			resolution_hz: 1_000_000, // 1 us ticks
			mem_block_symbols: 48,    // full hardware block on ESP32-C3
			intr_priority: 0,
			..Default::default()
		};
		let mut chan: sys::rmt_channel_handle_t = ptr::null_mut();
		sys::esp!(sys::rmt_new_rx_channel(&cfg, &mut chan))?;
		// rmt_new_rx_channel enables internal pull-up; disable it so we don't load the stock MCU.
		sys::esp!(sys::gpio_pullup_dis(PIN_PPM_IN))?;
		sys::esp!(sys::gpio_pulldown_dis(PIN_PPM_IN))?;

		let cbs = sys::rmt_rx_event_callbacks_t { on_recv_done: Some(on_recv_done) };
		sys::esp!(sys::rmt_rx_register_event_callbacks(chan, &cbs, ptr::null_mut()))?;
		sys::esp!(sys::rmt_enable(chan))?;
		sys::esp!(sys::rmt_receive(
			chan,
			ptr::addr_of_mut!(RMT_BUF) as *mut c_void,
			RMT_BUF_LEN * size_of::<sys::rmt_symbol_word_t>(),
			ptr::addr_of!(RMT_RX_CFG),
		))?;

		let args = sys::esp_timer_create_args_t {
			callback: Some(sample_button),
			name: c"button".as_ptr(),
			..Default::default()
		};
		let mut timer: sys::esp_timer_handle_t = ptr::null_mut();
		sys::esp!(sys::esp_timer_create(&args, &mut timer))?;
		sys::esp!(sys::esp_timer_start_periodic(timer, BUTTON_SAMPLE_MS as u64 * 1000))?;
	}
	Ok(())
}


fn now_ms() -> u32 {
	(unsafe { sys::esp_timer_get_time() } / 1000) as u32
}


// A complete frame arrived within PPM_TIMEOUT_MS, or the bind button is held (including its release
// until PPM is back): then the last frame stays valid, so a press doesn't count as a lost signal.
// button_held() bounds that: BUTTON_HOLD_MAX_MS down, plus the release.
pub fn fresh() -> bool {
	let held = button_held();
	frame_age_ms().is_some_and(|age| age < PPM_TIMEOUT_MS || held)
}


// Bind button. A timer samples the line every BUTTON_SAMPLE_MS, and so does every other caller
// (each radio packet in FLY, each main-loop pass).
//   press:   LOW continuously for BUTTON_LOW_MS (samples at most BUTTON_SAMPLE_GAP_MS apart, so two
//            400 us separators with a stall between can't pass for it) and no frame for
//            BUTTON_MIN_MS, while the signal was still healthy (frame younger than PPM_TIMEOUT_MS):
//            a LOW that starts after the signal was already lost is not a press and holds nothing
//   release: HIGH, final once a good frame arrived or BUTTON_RELEASE_MS after the first HIGH sample.
//            LOW for BUTTON_LOW_MS again before that keeps the sticks held: the same press after a
//            bounce, the next press after BUTTON_UP_MS HIGH (fast taps leave no time for a frame
//            between). A single LOW sample may be a PPM separator and changes nothing
//   abort:   still down when the frame is BUTTON_HOLD_MAX_MS old: a lost signal (a stock MCU that
//            died with its pin LOW looks the same), not counted as a press. Not while a release is
//            pending: that is decided by the release rule
static LOW_SINCE_MS: AtomicU32 = AtomicU32::new(0); // 0 = not counting
static HIGH_SINCE_MS: AtomicU32 = AtomicU32::new(0); // release pending since (0 = none)
static LAST_SAMPLE_MS: AtomicU32 = AtomicU32::new(0);
static HELD: AtomicBool = AtomicBool::new(false); // a press is down (or its release is pending)
static FRAMES_AT_HIGH: AtomicU32 = AtomicU32::new(0);
static HELD_END_MS: AtomicU32 = AtomicU32::new(0); // when the last counted press was released
static PRESSES: AtomicU32 = AtomicU32::new(0); // completed presses since boot
static ABORTED: AtomicBool = AtomicBool::new(false); // for button_aborted()


// Completed presses since boot (button.rs counts bursts from this, so a busy main loop can't
// miss a tap).
pub fn button_presses() -> u32 {
	PRESSES.load(Relaxed)
}


// A press is down now (or its release isn't final yet).
pub fn button_down() -> bool {
	HELD.load(Relaxed)
}


// A held press was aborted as a lost signal since the last call (button_held() runs in the radio
// timer and must not log itself).
pub fn button_aborted() -> bool {
	ABORTED.swap(false, Relaxed)
}


// The line is LOW and that can still become a press (the signal isn't lost yet).
pub fn button_pending() -> bool {
	line_low() && frame_age_ms().is_some_and(|a| a < PPM_TIMEOUT_MS)
}


// Time (ms) the last counted press was released.
pub fn button_release_ms() -> u32 {
	HELD_END_MS.load(Relaxed)
}


// Signed ms from t to now: a t stored by another thread a moment later gives a small negative
// value instead of wrapping to ~49 days
fn since(now: u32, t: u32) -> i32 {
	now.wrapping_sub(t) as i32
}


// Samples the line and returns whether the sticks may be held for the button.
pub fn button_held() -> bool {
	let now = now_ms();
	let gap = since(now, LAST_SAMPLE_MS.swap(now, Relaxed));
	let age = frame_age_ms();
	let held = HELD.load(Relaxed);

	// abort: held so long the signal counts as lost (HELD is cleared once, by whichever thread)
	if held && HIGH_SINCE_MS.load(Relaxed) == 0 && age.is_none_or(|a| a >= BUTTON_HOLD_MAX_MS) {
		if HELD.swap(false, Relaxed) {
			ABORTED.store(true, Relaxed);
		}
		LOW_SINCE_MS.store(0, Relaxed);
		return false;
	}

	if !line_low() {
		LOW_SINCE_MS.store(0, Relaxed);
		if !held {
			return false;
		}
		let hs = HIGH_SINCE_MS.load(Relaxed);
		if hs == 0 {
			// the snapshot first: another thread acts on it as soon as HIGH_SINCE_MS is set
			FRAMES_AT_HIGH.store(FRAMES.load(Relaxed), Relaxed);
			HIGH_SINCE_MS.store(now | 1, Relaxed);
			return true;
		}
		let frame_back = FRAMES.load(Relaxed) != FRAMES_AT_HIGH.load(Relaxed);
		if (frame_back || since(now, hs) >= BUTTON_RELEASE_MS as i32) && HELD.swap(false, Relaxed) {
			HIGH_SINCE_MS.store(0, Relaxed);
			HELD_END_MS.store(hs, Relaxed);
			PRESSES.fetch_add(1, Relaxed);
		}
		return HELD.load(Relaxed);
	}

	// LOW
	let mut start = LOW_SINCE_MS.load(Relaxed);
	if start == 0 || !(0..=BUTTON_SAMPLE_GAP_MS as i32).contains(&gap) {
		start = now | 1; // never 0 (= not counting); 1 ms late at worst
		LOW_SINCE_MS.store(start, Relaxed);
	}
	let low_long = since(now, start) >= BUTTON_LOW_MS as i32;
	if held {
		if low_long {
			// down again, no release pending (swap: only one thread counts the press)
			let hs = HIGH_SINCE_MS.swap(0, Relaxed);
			if hs != 0 && since(start, hs) >= BUTTON_UP_MS as i32 {
				HELD_END_MS.store(hs, Relaxed);
				PRESSES.fetch_add(1, Relaxed);
			}
		}
		return true;
	}
	let qualifies = low_long && age.is_some_and(|a| (BUTTON_MIN_MS..PPM_TIMEOUT_MS).contains(&a));
	if qualifies {
		HIGH_SINCE_MS.store(0, Relaxed);
		HELD.store(true, Relaxed);
	}
	qualifies
}


// ms since the last good frame (None before the first one).
pub fn frame_age_ms() -> Option<u32> {
	// Frame time before the clock: a frame arriving in between would otherwise look 49 days old
	let last = LAST_FRAME_MS.load(Relaxed);
	(FRAMES.load(Relaxed) > 0).then(|| now_ms().wrapping_sub(last))
}


// The PPM line is LOW right now (between frames it idles HIGH; only the bind button holds it LOW).
pub fn line_low() -> bool {
	unsafe { sys::gpio_get_level(PIN_PPM_IN) == 0 }
}


// Copy the last complete frame; returns the channel count.
pub fn read(out: &mut [u16; PPM_MAX_CH]) -> usize {
	loop {
		let s1 = SEQ.load(Acquire);
		if s1 & 1 == 1 {
			continue;
		}
		let n = COUNT.load(Relaxed);
		for (o, v) in out.iter_mut().zip(LAST.iter()).take(n) {
			*o = v.load(Relaxed);
		}
		if SEQ.load(Acquire) == s1 {
			return n;
		}
	}
}


// (dropped frames, channel-count changes, rejected pulses, max us between frames since last call)
pub fn stats() -> (u32, u32, u32, u32) {
	(BAD.load(Relaxed), ODD.load(Relaxed), PULSE_REJ.load(Relaxed), MAX_IV.swap(0, Relaxed))
}


pub fn frames() -> u32 {
	FRAMES.load(Relaxed)
}
