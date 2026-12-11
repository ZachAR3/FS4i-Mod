// Logger that prints like ESP-IDF's (serial console) and also keeps the last lines in RAM,
// so they can be saved with the flight log and served over Wi-Fi in CONFIG.

use std::collections::VecDeque;
use std::sync::Mutex;

use esp_idf_svc::log::{EspIdfLogFilter, EspIdfLogger};
use log::{Log, Metadata, Record};

const KEEP: usize = 24;

static INNER: EspIdfLogger<EspIdfLogFilter> = EspIdfLogger::new(EspIdfLogFilter::new());
static LINES: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
static LOGGER: Capture = Capture;


struct Capture;


impl Log for Capture {
	fn enabled(&self, m: &Metadata) -> bool {
		INNER.enabled(m)
	}


	fn log(&self, r: &Record) {
		INNER.log(r);
		if !self.enabled(r.metadata()) {
			return;
		}
		let ms = unsafe { esp_idf_svc::sys::esp_timer_get_time() } / 1000;
		let mut line = format!("{} ({ms}) {}: {}", r.level().as_str().chars().next().unwrap_or('?'), r.target(), r.args());
		crate::model::truncate_utf8(&mut line, 120);
		if let Ok(mut l) = LINES.lock() {
			if l.len() == KEEP {
				l.pop_front();
			}
			l.push_back(line);
		}
	}


	fn flush(&self) {}
}


pub fn init() {
	let _ = log::set_logger(&LOGGER);
	INNER.filter().initialize();
}


// The captured lines, oldest first.
pub fn lines() -> Vec<String> {
	LINES.lock().map(|l| l.iter().cloned().collect()).unwrap_or_default()
}
