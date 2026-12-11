// FLY-mode diagnostics: a 250 ms sample of the link, kept for the last ~25 s, saved to NVS
// every few seconds and served as text at GET /log in CONFIG. Each save stalls the packet timer
// for a few to tens of ms, so the sample right after one carries the S flag.

use std::time::{Duration, Instant};

use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault};

use crate::config::FLIGHT_LOG_TO_FLASH;
use crate::logcap;

pub const REC_MS: u64 = 250;
const REC_N: usize = 100;
const REC_SIZE: usize = 32;
const SAVE_EVERY: Duration = Duration::from_secs(5);
const NS: &str = "flog";

pub const F_PPM_OK: u8 = 1;
pub const F_ARMED: u8 = 2;
pub const F_AFTER_SAVE: u8 = 4;


#[derive(Clone, Copy, Default)]
pub struct Rec {
	pub t_ms: u32,
	pub pkts: u16,    // packets sent in this 250 ms (want ~65)
	pub frames: u16,  // stock PPM frames received in this 250 ms (~14)
	pub gap_min: u16, // packet interval min/max in us (want 3850)
	pub gap_max: u16,
	pub run_max: u16, // longest packet routine in us
	pub flags: u8,
	pub inp: [u16; 4], // sticks from the stock MCU (ail ele thr rud)
	pub out: [u16; 4], // what went into the packets
}


impl Rec {
	fn to_bytes(self) -> [u8; REC_SIZE] {
		let mut b = [0u8; REC_SIZE];
		b[0..4].copy_from_slice(&self.t_ms.to_le_bytes());
		let w = [self.pkts, self.frames, self.gap_min, self.gap_max, self.run_max];
		for (i, v) in w.iter().enumerate() {
			b[4 + 2 * i..6 + 2 * i].copy_from_slice(&v.to_le_bytes());
		}
		b[14] = self.flags;
		for i in 0..4 {
			b[16 + 2 * i..18 + 2 * i].copy_from_slice(&self.inp[i].to_le_bytes());
			b[24 + 2 * i..26 + 2 * i].copy_from_slice(&self.out[i].to_le_bytes());
		}
		b
	}


	fn from_bytes(b: &[u8]) -> Self {
		let u16_at = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
		Self {
			t_ms: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
			pkts: u16_at(4),
			frames: u16_at(6),
			gap_min: u16_at(8),
			gap_max: u16_at(10),
			run_max: u16_at(12),
			flags: b[14],
			inp: [u16_at(16), u16_at(18), u16_at(20), u16_at(22)],
			out: [u16_at(24), u16_at(26), u16_at(28), u16_at(30)],
		}
	}
}


pub struct FlightLog {
	nvs: Option<EspNvs<NvsDefault>>,
	ring: Vec<Rec>,
	next: usize,
	len: usize,
	saves: u32,
	last_save: Instant,
	just_saved: bool,
	header: [u32; 2], // boot number, bus self-test errors
}


impl FlightLog {
	// Starts a new FLY session (replaces the stored log once the first save happens).
	pub fn new(part: &EspDefaultNvsPartition, boot: u32, spi_errors: u32) -> Self {
		let nvs = if FLIGHT_LOG_TO_FLASH { EspNvs::new(part.clone(), NS, true).ok() } else { None };
		Self {
			nvs,
			ring: vec![Rec::default(); REC_N],
			next: 0,
			len: 0,
			saves: 0,
			last_save: Instant::now(),
			just_saved: false,
			header: [boot, spi_errors],
		}
	}


	pub fn push(&mut self, mut r: Rec) {
		if self.just_saved {
			r.flags |= F_AFTER_SAVE;
			self.just_saved = false;
		}
		self.ring[self.next] = r;
		self.next = (self.next + 1) % REC_N;
		self.len = (self.len + 1).min(REC_N);
		if self.last_save.elapsed() >= SAVE_EVERY {
			self.save();
		}
	}


	fn save(&mut self) {
		self.last_save = Instant::now();
		let Some(nvs) = self.nvs.as_ref() else { return };
		self.saves += 1;
		let mut blob = Vec::with_capacity(16 + self.len * REC_SIZE);
		for v in [self.header[0], self.header[1], self.saves, self.len as u32] {
			blob.extend_from_slice(&v.to_le_bytes());
		}
		let start = (self.next + REC_N - self.len) % REC_N;
		for i in 0..self.len {
			blob.extend_from_slice(&self.ring[(start + i) % REC_N].to_bytes());
		}
		if let Err(e) = nvs.set_blob("rec", &blob) {
			log::warn!("flight log save failed: {e:?}");
		}
		let mut text = logcap::lines().join("\n");
		crate::model::truncate_utf8(&mut text, 2000);
		let _ = nvs.set_blob("log", text.as_bytes());
		self.just_saved = true;
	}
}


// Text report of the last saved FLY session.
pub fn render(part: &EspDefaultNvsPartition) -> String {
	let mut out = String::new();
	let Ok(nvs) = EspNvs::<NvsDefault>::new(part.clone(), NS, true) else {
		return "no flight log (NVS unavailable)\n".into();
	};
	let mut buf = vec![0u8; 16 + REC_N * REC_SIZE];
	match nvs.get_blob("rec", &mut buf) {
		Ok(Some(b)) if b.len() >= 16 => {
			let w = |i: usize| u32::from_le_bytes([b[4 * i], b[4 * i + 1], b[4 * i + 2], b[4 * i + 3]]);
			let (boot, spi, saves, n) = (w(0), w(1), w(2), w(3) as usize);
			out += &format!(
				"FLY session: boot #{boot}, A7105 bus self-test errors {spi}/{}, saves {saves}, {n} samples every {REC_MS} ms\n",
				crate::a7105::SELF_TEST_N
			);
			out += "flags: P = stick PPM ok, A = throttle armed, S = first sample after a flash save (expect a gap spike)\n";
			out += "  t_ms  pkts frames gap_min gap_max run_max flags hop | in  ail  ele  thr  rud | out  ail  ele  thr  rud\n";
			for i in 0..n {
				let o = 16 + i * REC_SIZE;
				if o + REC_SIZE > b.len() {
					break;
				}
				let r = Rec::from_bytes(&b[o..o + REC_SIZE]);
				let f = format!(
					"{}{}{}",
					if r.flags & F_PPM_OK != 0 { 'P' } else { '-' },
					if r.flags & F_ARMED != 0 { 'A' } else { '-' },
					if r.flags & F_AFTER_SAVE != 0 { 'S' } else { '-' }
				);
				out += &format!(
					"{:6} {:5} {:6} {:7} {:7} {:7} {:>5} {:3} | {:>8} {:4} {:4} {:4} | {:>8} {:4} {:4} {:4}\n",
					r.t_ms, r.pkts, r.frames, r.gap_min, r.gap_max, r.run_max, f, r.flags >> 4,
					r.inp[0], r.inp[1], r.inp[2], r.inp[3], r.out[0], r.out[1], r.out[2], r.out[3]
				);
			}
		}
		_ => out += "no FLY session saved yet\n",
	}
	let mut lbuf = vec![0u8; 2100];
	if let Ok(Some(l)) = nvs.get_blob("log", &mut lbuf) {
		out += "\n--- log lines from that FLY session ---\n";
		out += &String::from_utf8_lossy(l);
		out += "\n";
	}
	out
}
