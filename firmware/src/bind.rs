// AFHDS 2A bind, following DIY-Multiprotocol's AFHDS2A_a7105.ino (GPL-3):
//   BIND1..3: bind packets (0xBB / 0xBC) alternating on channels 0x0D / 0x8C at bind power,
//             listening between packets for the receiver's 0xBC reply carrying its ID
//   BIND4:    4 confirmation packets with the receiver ID
// The receiver must be in bind mode first. Returns the new binding for the model to store.
// If nobody answers within the listen window we finish one-way like the stock FS-i4 (which
// never listens): send the confirmations anyway and keep RX ID FF FF FF FF.

use std::time::Duration;

use esp_idf_svc::sys;

use crate::a7105;
use crate::model::Binding;

const PERIOD_US: i64 = crate::config::AFHDS2A_PERIOD_US as i64;


pub struct Bound {
	pub binding: Binding,
	pub two_way: bool, // the receiver answered, so its RX ID is known
	pub diag: String,  // short summary of what the radio saw (for the app / logs)
}


// Tunables, all optional in the app's bind command (defaults = Multiprotocol behaviour)
#[derive(serde::Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Opts {
	pub power: u8,       // A7105 power register 0x28 during bind (0x00 = -23 dBm ... 0x3F = max)
	pub listen_s: u32,   // seconds of BIND1..3 before finishing (one-way if nobody answered)
	pub p9_base: u8,     // packet[9] for BIND2 (Multiprotocol: 0; BIND3/4 follow +1)
	pub no_rx: bool,     // never switch to RX (like the stock TX)
	pub confirms: u32,   // BIND4 confirmation packets
	pub only_bb: bool,   // only send BIND1 (0xBB) packets during the listen window
	pub tx_wait_us: u32, // max wait for TX done before switching to RX
}


impl Default for Opts {
	fn default() -> Self {
		Self { power: 0x00, listen_s: 12, p9_base: 0, no_rx: false, confirms: 4, only_bb: false, tx_wait_us: 2500 }
	}
}


fn now_us() -> i64 {
	unsafe { sys::esp_timer_get_time() }
}


// Hop channels from the ID (based on DIY-Multiprotocol AFHDS2A_calc_channels): 16 channels over
// 4 bands, at least 5 apart, kept inside channels 12..=147 so the receiver's VCO locks on every hop
pub fn calc_channels(id: u32, addr3: u8) -> [u8; 16] {
	let mut hf = [0u8; 16];
	let mut idx = 0usize;
	let mut rnd = id;
	while idx < 16 {
		let band_no = ((((idx << 1) | ((idx >> 1) & 1)) + usize::from(addr3)) & 3) as u32;
		rnd = rnd.wrapping_mul(0x0019_660D).wrapping_add(0x3C6E_F35F);
		let next = (12 + band_no * 34 + ((rnd >> idx) % 34)) as u8;
		if hf[..idx].iter().any(|&h| (i16::from(h) - i16::from(next)).abs() < 5) {
			continue;
		}
		hf[idx] = next;
		idx += 1;
	}
	hf
}


fn build(pkt: &mut [u8; 39], phase: u8, b: &Binding, p9_base: u8) {
	let p = &mut pkt[1..]; // payload (pkt[0] = FIFO address)
	p.fill(0);
	p[1..5].copy_from_slice(&b.tx_id);
	p[5..9].fill(0xFF);
	p[10] = 0x00;
	p[11..27].copy_from_slice(&b.hops);
	p[27..37].fill(0xFF);
	if phase == 1 {
		p[0] = 0xBB;
		p[9] = 0x01;
	} else {
		p[0] = 0xBC;
		if phase == 4 {
			p[5..9].copy_from_slice(&b.rx_id);
			p[11..27].fill(0xFF);
		}
		// Multiprotocol sends 0/1/2 for BIND2/3/4. Our phases count from 1, hence phase - 2
		p[9] = (phase - 2 + p9_base).min(2 + p9_base);
		p[27] = 0x01;
		p[28] = 0x80;
	}
	p[37] = 0x00;
}


// Runs the bind exchange (blocks for opts.listen_s + a few ms). progress gets status text
pub fn run(opts: &Opts, pa_mode: u8, freq_offset: i16, mut progress: impl FnMut(&str)) -> anyhow::Result<Bound> {
	let id = unsafe { sys::esp_random() };
	let tx_id = id.to_le_bytes();
	let mut b = Binding { tx_id, rx_id: [0xFF; 4], hops: calc_channels(id, tx_id[3]), hop_offset: 0 };
	log::info!("bind: {opts:?} pa={pa_mode} lo={freq_offset} tx_id {:02X?} hops {:02X?}", b.tx_id, b.hops);

	a7105::begin_with(opts.power, pa_mode, freq_offset).map_err(|e| anyhow::anyhow!("A7105: {e:?}"))?;
	let mut pkt = [0u8; 39];
	pkt[0] = 0x05;
	let mut rx = [0u8; 37];
	let mut phase = 1u8;
	let mut count: u32 = 0;
	let mut confirm = 0;
	let mut two_way = false;
	let mut in_rx = false;
	// diagnostics
	let (mut busy, mut crc_err, mut frames) = (0u32, 0u32, 0u32);
	let mut types: Vec<(u8, u32)> = Vec::new();
	let mut sample = String::new();
	let t_end = now_us() + i64::from(opts.listen_s) * 1_000_000;
	let mut next = now_us();
	progress("waiting RX");

	loop {
		while now_us() < next {
			if next - now_us() > 1500 {
				std::thread::sleep(Duration::from_millis(1));
			}
		}
		next += PERIOD_US;

		// Did the receiver answer in the last RX window? Read before writing the next packet,
		// the A7105 FIFO is shared
		if in_rx {
			let mode = a7105::read_reg(0x00);
			if mode & 0x01 != 0 {
				busy += 1; // still listening: nothing arrived
			} else if mode & (1 << 5) != 0 {
				crc_err += 1;
			} else {
				a7105::read_fifo(&mut rx);
				frames += 1;
				if let Some(t) = types.iter_mut().find(|t| t.0 == rx[0]) {
					t.1 += 1;
				} else if types.len() < 6 {
					types.push((rx[0], 1));
					if sample.len() < 120 {
						for x in &rx[..12] {
							sample.push_str(&format!("{x:02X}"));
						}
						sample.push(' ');
					}
				}
				if phase != 4 && rx[0] == 0xBC && rx[9] == 0x01 {
					b.rx_id.copy_from_slice(&rx[5..9]);
					two_way = true;
					log::info!("bind: receiver answered, rx_id {:02X?}", b.rx_id);
					progress("RX found");
					phase = 4;
				}
			}
			in_rx = false;
		}
		if phase != 4 && now_us() > t_end {
			log::info!("bind: no reply after {} s, finishing one-way", opts.listen_s);
			progress("one-way");
			phase = 4;
		}

		// Send the next bind packet
		build(&mut pkt, phase, &b, opts.p9_base);
		a7105::strobe(a7105::STROBE_STANDBY);
		a7105::set_txrx_mode(true, pa_mode);
		a7105::xfer(&[a7105::STROBE_RST_WRPTR]);
		a7105::xfer(&pkt);
		a7105::xfer(&[0x0F, if count % 2 == 1 { 0x0D } else { 0x8C }]);
		a7105::strobe(a7105::STROBE_TX);
		count += 1;

		if phase == 4 {
			confirm += 1;
			if confirm >= opts.confirms.max(1) {
				let t0 = now_us();
				while a7105::read_reg(0x00) & 0x01 != 0 && now_us() - t0 < 2000 {}
				a7105::strobe(a7105::STROBE_STANDBY);
				let types: Vec<String> = types.iter().map(|(t, n)| format!("{t:02X}x{n}")).collect();
				let diag = format!("pkts {count} busy {busy} crc_err {crc_err} frames {frames} [{}] {}",
					types.join(","), sample.trim_end());
				log::info!("bind: done, rx_id {:02X?}, two-way {two_way}; {diag}", b.rx_id);
				return Ok(Bound { binding: b, two_way, diag });
			}
			continue;
		}

		// Wait for the packet to leave (1.0-1.5 ms on this module), then listen until the next
		// slot. Switching to RX earlier cuts the packet short on air
		let t0 = now_us();
		while a7105::read_reg(0x00) & 0x01 != 0 && now_us() - t0 < i64::from(opts.tx_wait_us) {}
		if !opts.no_rx {
			if count & 0x40 != 0 {
				a7105::set_txrx_off(pa_mode); // LNA off now and then (close range)
			} else {
				a7105::set_txrx_mode(false, pa_mode);
			}
			a7105::strobe(a7105::STROBE_RX);
			in_rx = true;
		} else {
			a7105::strobe(a7105::STROBE_STANDBY);
		}
		phase = if opts.only_bb || phase >= 3 { 1 } else { phase + 1 };
	}
}


// Radio self-check for debugging bind/telemetry: reads the chip back in each GIO (PA/LNA
// switch) setting and samples MODE during one test packet on channel 0x8C at minimum power.
// The radio must be stopped
pub fn probe() -> String {
	use std::fmt::Write;
	let mut o = String::new();
	if let Err(e) = a7105::begin(0x00) {
		return format!("begin failed: {e:?}");
	}
	let id = |o: &mut String, l: &str| {
		let _ = write!(o, "{l} id {:02X?} m{:02X}; ", a7105::read_id(), a7105::read_reg(0x00));
	};
	id(&mut o, "begin");
	a7105::write_reg(0x0B, 0x01);
	a7105::write_reg(0x0C, 0x3C);
	id(&mut o, "gio_default");
	a7105::set_txrx(false);
	id(&mut o, "rx_sw");
	a7105::set_txrx(true);
	id(&mut o, "tx_sw");

	// one TX: sample MODE over time
	let mut pkt = [0u8; 39];
	pkt[0] = 0x05;
	pkt[1] = 0xBB;
	a7105::strobe(a7105::STROBE_STANDBY);
	a7105::xfer(&[a7105::STROBE_RST_WRPTR]);
	a7105::xfer(&pkt);
	a7105::xfer(&[0x0F, 0x8C]);
	a7105::strobe(a7105::STROBE_TX);
	let t0 = now_us();
	let _ = write!(o, "TX:");
	for at in [0i64, 50, 150, 300, 600, 1000, 1500, 2500] {
		while now_us() - t0 < at {}
		let _ = write!(o, " {at}={:02X}", a7105::read_reg(0x00));
	}
	a7105::strobe(a7105::STROBE_STANDBY);

	// RX for 3 ms
	a7105::set_txrx(false);
	a7105::strobe(a7105::STROBE_RX);
	let t0 = now_us();
	let _ = write!(o, "; RX:");
	for at in [0i64, 100, 500, 1500, 3000] {
		while now_us() - t0 < at {}
		let _ = write!(o, " {at}={:02X}", a7105::read_reg(0x00));
	}
	a7105::strobe(a7105::STROBE_STANDBY);
	a7105::set_txrx(true);
	id(&mut o, "; end");
	o
}
