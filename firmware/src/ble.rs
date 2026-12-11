// Bluetooth LE: the app link (always on) and, in SIM mode, a HID gamepad.
// The app link is a "Nordic UART"-style service, so generic BLE terminal apps work for testing:
//   service 6e400001-b5a3-f393-e0a9-e50e24dcca9e
//   RX (app -> TX, write)  6e400002-...   TX (TX -> app, notify) 6e400003-...
// Messages are JSON objects, one per line, split across writes/notifications. See PROTOCOL.md.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex as StdMutex};

use esp32_nimble::enums::{AuthReq, PowerLevel, PowerType, SecurityIOCap};
use esp32_nimble::utilities::mutex::Mutex;
use esp32_nimble::{hid::*, uuid128, BLEAdvertisementData, BLECharacteristic, BLEDevice, BLEHIDDevice, NimbleProperties};

pub const DEVICE_NAME: &str = "FSi4-TX";

// Longest accepted line from the app (a full model is ~2 kB of JSON)
const MAX_LINE: usize = 8192;
// NimBLE buffers kept free for the stack itself. With the pool drained by notifications the
// MTU exchange gets refused and the link stays at MTU 23 for good
const MBUF_RESERVE: i32 = 12;
// Lines cut short because NimBLE stayed out of buffers (shown in the status stream)
pub static NOTIFY_DROPS: AtomicU32 = AtomicU32::new(0);

const GAMEPAD_ID: u8 = 0x01;
// SIM connection interval to ask for (1.25 ms units) and how often per link
const FAST_ITVL: u16 = 6;
const FAST_LINK_TRIES: u8 = 3;

// 8 axes (16 bit, 0..2047) + 8 buttons.
const GAMEPAD_REPORT: &[u8] = hid!(
	(USAGE_PAGE, 0x01), // Generic Desktop
	(USAGE, 0x05),      // Game Pad
	(COLLECTION, 0x01), // Application
	(REPORT_ID, GAMEPAD_ID),
	(USAGE_PAGE, 0x01),
	(USAGE, 0x30), // X
	(USAGE, 0x31), // Y
	(USAGE, 0x32), // Z
	(USAGE, 0x33), // Rx
	(USAGE, 0x34), // Ry
	(USAGE, 0x35), // Rz
	(USAGE, 0x36), // Slider
	(USAGE, 0x37), // Dial
	(LOGICAL_MINIMUM, 0x00),
	(LOGICAL_MAXIMUM, 0xFF, 0x07), // 2047
	(REPORT_SIZE, 0x10),
	(REPORT_COUNT, 0x08),
	(HIDINPUT, 0x02), // Data, Var, Abs
	(USAGE_PAGE, 0x09), // Buttons
	(USAGE_MINIMUM, 0x01),
	(USAGE_MAXIMUM, 0x08),
	(LOGICAL_MINIMUM, 0x00),
	(LOGICAL_MAXIMUM, 0x01),
	(REPORT_SIZE, 0x01),
	(REPORT_COUNT, 0x08),
	(HIDINPUT, 0x02),
	(END_COLLECTION),
);


pub struct Ble {
	tx: Arc<Mutex<BLECharacteristic>>,
	gamepad: Option<Arc<Mutex<BLECharacteristic>>>,
	lines: Receiver<String>,
	asked: StdMutex<HashMap<u16, u8>>, // interval requests sent per connection handle
}


fn power_level(dbm: i8) -> PowerLevel {
	match dbm {
		i8::MIN..=-11 => PowerLevel::N12,
		-10..=-8 => PowerLevel::N9,
		-7..=-5 => PowerLevel::N6,
		-4..=-2 => PowerLevel::N3,
		-1..=1 => PowerLevel::N0,
		2..=4 => PowerLevel::P3,
		5..=7 => PowerLevel::P6,
		_ => PowerLevel::P9,
	}
}


// The setting is kept low for FLY: the phone is ~1 m away and the model's receiver must not hear
// us. SIM always uses full power: no receiver, and at -12 dBm a PC beside the transmitter heard
// it at -87 dBm and lost the link within seconds
pub fn set_power(dbm: i8) {
	let dbm = if crate::status::mode() == crate::modes::Mode::Sim { 9 } else { dbm };
	for t in [PowerType::Default, PowerType::Advertising] {
		let _ = BLEDevice::take().set_power(t, power_level(dbm));
	}
}


impl Ble {
	pub fn start(gamepad: bool, dbm: i8) -> anyhow::Result<Self> {
		let device = BLEDevice::take();
		BLEDevice::set_device_name(DEVICE_NAME)?;
		set_power(dbm);
		let _ = device.set_preferred_mtu(247);
		if gamepad {
			// Windows only accepts bonded HID devices.
			device.security().set_auth(AuthReq::all()).set_io_cap(SecurityIOCap::NoInputNoOutput).resolve_rpa();
		}

		let server = device.get_server();
		server.advertise_on_disconnect(true);
		// Incoming writes are collected as raw bytes and handed to the main loop per line
		// (decoded per line because names may be non-ASCII)
		let (sender, lines) = channel::<String>();
		let state: Arc<StdMutex<(HashMap<u16, Vec<u8>>, Sender<String>)>> = Arc::new(StdMutex::new((HashMap::new(), sender)));
		// One buffer per connection (SIM allows two). A half-received line from an earlier
		// connection must not be glued to the next one
		let st_conn = state.clone();
		server.on_connect(move |server, d| {
			if let Ok(mut st) = st_conn.lock() {
				st.0.remove(&d.conn_handle());
			}
			log::info!("BLE connected: {:?}, interval {} x 1.25 ms", d.address(), d.interval());
			// Advertising stops on connect. In SIM it goes on, so the app and a PC gamepad host
			// can both connect; in FLY one link (the app) is all we want next to the radio
			if gamepad && server.connected_count() < esp_idf_svc::sys::CONFIG_BT_NIMBLE_MAX_CONNECTIONS as usize {
				if let Err(e) = BLEDevice::take().get_advertising().lock().start() {
					log::warn!("BLE advertising restart failed: {e:?}");
				}
			}
		});
		let st_disc = state.clone();
		server.on_disconnect(move |d, r| {
			if let Ok(mut st) = st_disc.lock() {
				st.0.remove(&d.conn_handle());
			}
			log::info!("BLE disconnected ({r:?})");
		});

		let svc_uuid = uuid128!("6e400001-b5a3-f393-e0a9-e50e24dcca9e");
		let service = server.create_service(svc_uuid);
		let rx = service.lock().create_characteristic(
			uuid128!("6e400002-b5a3-f393-e0a9-e50e24dcca9e"),
			NimbleProperties::WRITE | NimbleProperties::WRITE_NO_RSP,
		);
		let tx = service
			.lock()
			.create_characteristic(uuid128!("6e400003-b5a3-f393-e0a9-e50e24dcca9e"), NimbleProperties::NOTIFY);

		rx.lock().on_write(move |args| {
			let Ok(mut st) = state.lock() else { return };
			let (bufs, sender) = &mut *st;
			let buf = bufs.entry(args.desc().conn_handle()).or_default();
			for &b in args.recv_data() {
				if b == b'\n' {
					let _ = sender.send(String::from_utf8_lossy(&std::mem::take(buf)).into_owned());
				} else if b != b'\r' && buf.len() < MAX_LINE {
					buf.push(b);
				}
			}
		});

		let mut adv = BLEAdvertisementData::new();
		adv.name(DEVICE_NAME).add_service_uuid(svc_uuid);

		let mut gp = None;
		if gamepad {
			let mut hid = BLEHIDDevice::new(server);
			let input = hid.input_report(GAMEPAD_ID);
			hid.manufacturer("DIY");
			hid.pnp(0x02, 0xE502, 0xA111, 0x0100);
			hid.hid_info(0x00, 0x01);
			hid.report_map(GAMEPAD_REPORT);
			hid.set_battery_level(100);
			adv.appearance(0x03C4).add_service_uuid(hid.hid_service().lock().uuid());
			gp = Some(input);
		}

		let advertising = device.get_advertising();
		// 250..300 ms between advertisements (units of 0.625 ms): less radio time than the default
		// 100..150 ms, and a phone still finds us within a second or two
		advertising.lock().scan_response(true).min_interval(400).max_interval(480).set_data(&mut adv)?;
		advertising.lock().start()?;
		log::info!("BLE advertising as {DEVICE_NAME}{}", if gamepad { " (gamepad)" } else { "" });
		Ok(Self { tx, gamepad: gp, lines, asked: StdMutex::new(HashMap::new()) })
	}


	pub fn connected_count(&self) -> usize {
		BLEDevice::take().get_server().connected_count()
	}


	pub fn connected(&self) -> bool {
		self.connected_count() > 0
	}


	// Someone (the app) has subscribed to the line characteristic, so send_line reaches it.
	// A gamepad-only (HID) link is connected but not subscribed.
	pub fn subscribed(&self) -> bool {
		self.connected() && self.tx.lock().subscribed_count() > 0
	}


	// SIM: a PC host picks a 30..50 ms connection interval on its own, so gamepad reports would
	// arrive in bursts 20-30 times a second. Asks every slower link for 7.5 ms (the minimum),
	// at most FAST_LINK_TRIES times per link in case the host settles for something else.
	// Called every few seconds: a request right at connect (pairing/encryption running) is ignored
	pub fn request_fast_links(&self) {
		let server = BLEDevice::take().get_server();
		let links: Vec<(u16, u16)> = server.connections().map(|c| (c.conn_handle(), c.interval())).collect();
		let Ok(mut asked) = self.asked.lock() else { return };
		asked.retain(|h, _| links.iter().any(|l| l.0 == *h));
		for (handle, itvl) in links {
			let tries = asked.entry(handle).or_insert(0);
			if itvl <= FAST_ITVL || *tries >= FAST_LINK_TRIES {
				continue;
			}
			*tries += 1;
			match server.update_conn_params(handle, FAST_ITVL, FAST_ITVL, 0, 200) {
				Ok(()) => log::info!("BLE link {handle}: interval {itvl} x 1.25 ms, asked for {FAST_ITVL}"),
				Err(e) => log::warn!("BLE link {handle}: interval request failed: {e:?}"),
			}
		}
	}


	// Connection interval of each link, in 1.25 ms units (status message)
	pub fn intervals() -> Vec<u16> {
		BLEDevice::take().get_server().connections().map(|c| c.interval()).collect()
	}


	// Smallest negotiated MTU of the connected clients (23 until the exchange has happened).
	pub fn mtu(&self) -> u16 {
		BLEDevice::take().get_server().connections().map(|c| c.mtu()).min().unwrap_or(23)
	}


	// Free NimBLE buffers are below the reserve: periodic data should be skipped, not queued.
	pub fn congested(&self) -> bool {
		unsafe { esp_idf_svc::sys::os_msys_num_free() < MBUF_RESERVE }
	}


	// Next complete line from the app, if any.
	pub fn try_recv(&self) -> Option<String> {
		self.lines.try_recv().ok()
	}


	// Sends one JSON line, split to fit the negotiated MTU. NimBLE has no back-pressure on
	// notifications, so each chunk is retried while it is out of buffers; if it stays full the
	// rest of the line is dropped but still ended with a newline (one bad line, no shifted stream)
	pub fn send_line(&self, line: &str) {
		if !self.connected() || self.tx.lock().subscribed_count() == 0 {
			return;
		}
		let server = BLEDevice::take().get_server();
		let conns: Vec<(u16, u16)> = server.connections().map(|c| (c.conn_handle(), c.mtu())).collect();
		let mtu = conns.iter().map(|c| c.1).min().unwrap_or(23);
		let chunk = usize::from(mtu.saturating_sub(3)).max(20);
		let mut data = line.as_bytes().to_vec();
		data.push(b'\n');
		for part in data.chunks(chunk) {
			if conns.iter().all(|&(handle, _)| self.notify_chunk(part, handle)) {
				continue;
			}
			// out of buffers for too long: give up on this line, but end it for everyone
			for &(handle, _) in &conns {
				self.notify_chunk(b"\n", handle);
			}
			return;
		}
	}


	// One notification to one connection, waiting up to ~150 ms while NimBLE is out of buffers.
	// Returns false only if it could not be queued (not subscribed counts as delivered)
	fn notify_chunk(&self, part: &[u8], handle: u16) -> bool {
		use esp_idf_svc::sys::{BLE_HS_EAGAIN, BLE_HS_EBUSY, BLE_HS_ENOMEM, BLE_HS_ENOMEM_EVT, BLE_HS_ESTALLED};
		// back-pressure: leave the reserve to the stack (bounded wait, then try anyway)
		for _ in 0..30 {
			if !self.congested() {
				break;
			}
			std::thread::sleep(std::time::Duration::from_millis(5));
		}
		for _ in 0..30 {
			let r = self.tx.lock().set_value(part).notify_with(part, handle);
			match r {
				Ok(()) => return true,
				Err(e)
					if matches!(
						e.code(),
						BLE_HS_ENOMEM | BLE_HS_ENOMEM_EVT | BLE_HS_EAGAIN | BLE_HS_EBUSY | BLE_HS_ESTALLED
					) =>
				{
					std::thread::sleep(std::time::Duration::from_millis(5));
				}
				// not subscribed / link gone: nothing more to do for this connection
				Err(_) => return true,
			}
		}
		NOTIFY_DROPS.fetch_add(1, Relaxed);
		false
	}


	// Gamepad report: 8 axes (0..2047) in descriptor order X, Y, Z, Rx, Ry, Rz, Slider, Dial + 8 buttons.
	pub fn send_gamepad(&self, axes: &[u16; 8], buttons: u8) {
		let Some(gp) = &self.gamepad else { return };
		if !self.connected() {
			return;
		}
		let mut r = [0u8; 17];
		for (i, &v) in axes.iter().enumerate() {
			r[2 * i..2 * i + 2].copy_from_slice(&v.min(2047).to_le_bytes());
		}
		r[16] = buttons;
		gp.lock().set_value(&r).notify();
	}
}
