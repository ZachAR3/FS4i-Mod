// Line console on the USB serial port (/dev/ttyACM0, 115200):
//   status | ppm | mode fly|sim|config | range on|off | reboot
// Uses ESP-IDF's default USB-Serial-JTAG console with polled input. The blocking driver made
// every log line hang forever on battery power (no USB host).

use std::io::Read;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use esp_idf_svc::nvs::EspDefaultNvsPartition;

use crate::modes::{self, Mode};
use crate::{afhds2a, ppm, status};


pub fn start(nvs: EspDefaultNvsPartition) -> anyhow::Result<()> {
	std::thread::Builder::new()
		.name("console".into())
		.stack_size(6144)
		.spawn(move || {
			let mut line = String::new();
			let mut buf = [0u8; 64];
			loop {
				match std::io::stdin().read(&mut buf) {
					Ok(n) if n > 0 => {
						for &c in &buf[..n] {
							if c == b'\n' || c == b'\r' {
								if !line.is_empty() {
									handle(line.trim(), &nvs);
									line.clear();
								}
							} else if line.len() < 80 {
								line.push(c as char);
							}
						}
					}
					// nothing to read (or no host): never spin
					_ => std::thread::sleep(Duration::from_millis(50)),
				}
			}
		})?;
	Ok(())
}


fn handle(cmd: &str, nvs: &EspDefaultNvsPartition) {
	match cmd {
		"" => {}
		"mode fly" => modes::reboot_into(nvs, Mode::Fly),
		"mode sim" => modes::reboot_into(nvs, Mode::Sim),
		"mode config" => modes::reboot_into(nvs, Mode::Config),
		"range on" | "range off" => {
			let on = cmd.ends_with("on");
			status::RANGE_CHECK.store(on, Relaxed);
			afhds2a::set_range_check(on);
			println!("range check {}", if on { "ON (low power)" } else { "off" });
		}
		"reboot" => esp_idf_svc::hal::reset::restart(),
		"ppm" => println!("{}", crate::ppmwatch::report()),
		"status" => {
			let mut c = [0u16; crate::config::PPM_MAX_CH];
			let n = ppm::read(&mut c);
			let (gmin, gmax, run) = afhds2a::take_timing();
			let out: Vec<u16> = afhds2a::OUT.iter().map(|v| v.load(Relaxed)).collect();
			println!(
				"mode={} packets={} ppm={} frames={} in={:?} out={:?} armed={}",
				status::mode().name(),
				afhds2a::packets_sent(),
				if ppm::fresh() { "ok" } else { "LOST" },
				ppm::frames(),
				&c[..n],
				out,
				afhds2a::ARMED.load(Relaxed)
			);
			println!(
				"timing since last status: packet interval {}..{} us (want 3850), packet routine max {} us | ip={} fw={}",
				if gmin == u32::MAX { 0 } else { gmin },
				gmax,
				run,
				status::ip(),
				env!("CARGO_PKG_VERSION")
			);
		}
		_ => println!("commands: status | ppm | mode fly|sim|config | range on|off | reboot"),
	}
}
