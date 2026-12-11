// 0.42" 72x40 SSD1306 on the ESP32-C3 board: 4 lines x 12 chars.

use embedded_graphics::{
	mono_font::{ascii::FONT_6X10, MonoTextStyle},
	pixelcolor::BinaryColor,
	prelude::*,
	text::{Baseline, Text},
};
use esp_idf_svc::hal::i2c::I2cDriver;
use ssd1306::{mode::BufferedGraphicsMode, prelude::*, I2CDisplayInterface, Ssd1306};

type Panel = Ssd1306<I2CInterface<I2cDriver<'static>>, DisplaySize72x40, BufferedGraphicsMode<DisplaySize72x40>>;


pub struct Display {
	panel: Option<Panel>,
	last: Vec<String>, // text on screen now
}


impl Display {
	// A missing/broken display is not fatal: the transmitter still works without it.
	pub fn new(i2c: I2cDriver<'static>) -> Self {
		let mut panel = Ssd1306::new(I2CDisplayInterface::new(i2c), DisplaySize72x40, DisplayRotation::Rotate0)
			.into_buffered_graphics_mode();
		let ok = panel.init().is_ok();
		if !ok {
			log::warn!("OLED init failed");
		}
		Self { panel: ok.then_some(panel), last: Vec::new() }
	}


	pub fn show(&mut self, lines: &[&str]) {
		let Some(panel) = self.panel.as_mut() else { return };
		// unchanged text: skip the redraw and the I2C transfer
		if self.last.len() == lines.len() && self.last.iter().zip(lines).all(|(a, b)| a == b) {
			return;
		}
		self.last = lines.iter().map(|l| l.to_string()).collect();
		panel.clear_buffer();
		let style = MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
		for (i, l) in lines.iter().take(4).enumerate() {
			let _ = Text::with_baseline(l, Point::new(0, 10 * i as i32), style, Baseline::Top).draw(panel);
		}
		let _ = panel.flush();
	}
}
