// CONFIG mode networking: Wi-Fi (home network, else our own access point), HTTP endpoints for
// firmware updates and mode changes, and a minimal mDNS responder for fsi4-tx.local.
//   curl -H "Expect:" --data-binary @fw.bin -H "X-OTA-Pass: <OTA_PASS>" http://fsi4-tx.local/ota
//   curl -X POST http://fsi4-tx.local/mode/fly

use std::net::{Ipv4Addr, UdpSocket};
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use anyhow::Context;
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::modem::Modem;
use esp_idf_svc::http::server::{Configuration as HttpConfig, EspHttpServer};
use esp_idf_svc::http::Method;
use esp_idf_svc::handle::RawHandle;
use esp_idf_svc::io::Write;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::ota::EspOta;
use esp_idf_svc::wifi::{
	AccessPointConfiguration, AuthMethod, BlockingWifi, ClientConfiguration, Configuration, EspWifi,
};

use crate::modes::{self, Mode};
use crate::secrets::*;
use crate::status;


pub struct Net {
	_wifi: BlockingWifi<EspWifi<'static>>,
	_http: EspHttpServer<'static>,
}


pub fn start(modem: Modem<'static>, sysloop: EspSystemEventLoop, nvs: EspDefaultNvsPartition) -> anyhow::Result<Net> {
	let mut wifi = BlockingWifi::wrap(EspWifi::new(modem, sysloop.clone(), Some(nvs.clone()))?, sysloop)?;
	// DHCP hostname (lets routers that register names find us too)
	let host = std::ffi::CString::new(HOSTNAME)?;
	unsafe {
		esp_idf_svc::sys::esp!(esp_idf_svc::sys::esp_netif_set_hostname(
			wifi.wifi().sta_netif().handle(),
			host.as_ptr()
		))?;
	}

	let sta = ClientConfiguration {
		ssid: WIFI_SSID.try_into().map_err(|_| anyhow::anyhow!("SSID too long"))?,
		password: WIFI_PASS.try_into().map_err(|_| anyhow::anyhow!("password too long"))?,
		..Default::default()
	};
	wifi.set_configuration(&Configuration::Client(sta))?;
	wifi.start()?;
	let joined = wifi.connect().and_then(|_| wifi.wait_netif_up()).is_ok();

	let ip = if joined {
		wifi.wifi().sta_netif().get_ip_info()?.ip
	} else {
		log::warn!("home Wi-Fi not reachable, starting access point FSi4-TX");
		let _ = wifi.stop();
		let ap = AccessPointConfiguration {
			ssid: "FSi4-TX".try_into().unwrap(),
			password: AP_PASS.try_into().map_err(|_| anyhow::anyhow!("AP password too long"))?,
			auth_method: AuthMethod::WPA2Personal,
			channel: 6,
			..Default::default()
		};
		wifi.set_configuration(&Configuration::AccessPoint(ap))?;
		wifi.start()?;
		wifi.wait_netif_up()?;
		wifi.wifi().ap_netif().get_ip_info()?.ip
	};
	status::set_ip(&ip.to_string());
	log::info!("CONFIG: http://{ip}/  ({HOSTNAME}.local)");

	let http = http_server(nvs)?;
	std::thread::Builder::new()
		.name("mdns".into())
		.stack_size(4096)
		.spawn(move || {
			if let Err(e) = mdns_responder(ip) {
				log::warn!("mDNS responder stopped: {e:?}");
			}
		})?;

	Ok(Net { _wifi: wifi, _http: http })
}


fn http_server(nvs: EspDefaultNvsPartition) -> anyhow::Result<EspHttpServer<'static>> {
	let mut server = EspHttpServer::new(&HttpConfig {
		stack_size: 10240,
		session_timeout: Duration::from_secs(20),
		..Default::default()
	})?;

	let nvs_log = nvs.clone();
	server.fn_handler("/log", Method::Get, move |req| -> anyhow::Result<()> {
		let mut body = crate::flightlog::render(&nvs_log);
		body += "\n--- this boot (CONFIG) ---\n";
		body += &crate::logcap::lines().join("\n");
		body += "\n";
		req.into_ok_response()?.write_all(body.as_bytes())?;
		Ok(())
	})?;

	server.fn_handler("/ppm", Method::Get, |req| -> anyhow::Result<()> {
		let body = crate::ppmwatch::report().to_string() + "\n";
		req.into_ok_response()?.write_all(body.as_bytes())?;
		Ok(())
	})?;

	server.fn_handler("/", Method::Get, |req| {
		let body = format!(
			"fsi4-tx {} | mode {} | ip {}\nGET /log, GET /ppm, POST /ota (X-OTA-Pass), POST /mode/<fly|sim|config>, POST /reboot\n",
			env!("CARGO_PKG_VERSION"),
			status::mode().name(),
			status::ip()
		);
		req.into_ok_response()?.write_all(body.as_bytes())
	})?;

	let nvs_ota = nvs.clone();
	server.fn_handler("/ota", Method::Post, move |mut req| -> anyhow::Result<()> {
		if req.header("X-OTA-Pass") != Some(OTA_PASS) {
			req.into_status_response(403)?.write_all(b"bad or missing X-OTA-Pass\n")?;
			return Ok(());
		}
		let total: usize = req.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
		let mut ota = EspOta::new()?;
		let mut upd = ota.initiate_update()?;
		let mut buf = vec![0u8; 4096];
		let mut done = 0usize;
		// Any exit except a completed update puts the display back to "no update running"
		struct OtaProgress(bool);
		impl Drop for OtaProgress {
			fn drop(&mut self) {
				if !self.0 {
					status::OTA_PCT.store(-1, Relaxed);
				}
			}
		}
		let mut progress = OtaProgress(false);
		status::OTA_PCT.store(0, Relaxed);
		loop {
			let n = match req.read(&mut buf) {
				Ok(0) => break,
				Ok(n) => n,
				Err(e) => {
					let _ = upd.abort();
					return Err(anyhow::anyhow!("receive failed: {e:?}"));
				}
			};
			if let Err(e) = upd.write(&buf[..n]) {
				let _ = upd.abort();
				return Err(e).context("flash write");
			}
			done += n;
			if total > 0 {
				status::OTA_PCT.store((done * 100 / total).min(99) as i32, Relaxed);
			}
		}
		if let Err(e) = upd.complete() {
			let msg = format!("image rejected: {e:?}\n");
			log::warn!("OTA: {}", msg.trim_end());
			req.into_status_response(400)?.write_all(msg.as_bytes())?;
			return Ok(());
		}
		// The image is in place: from here on we reboot, so keep showing 100 %.
		progress.0 = true;
		status::OTA_PCT.store(100, Relaxed);
		let _ = req
			.into_ok_response()
			.and_then(|mut r| r.write_all(format!("OK: {done} bytes, rebooting into CONFIG\n").as_bytes()));
		// Into CONFIG: the new image only marks itself valid once Wi-Fi + this server work
		// again, otherwise the bootloader rolls back to the old one
		reboot_soon(nvs_ota.clone(), Mode::Config);
		Ok(())
	})?;

	for (uri, m) in [("/mode/fly", Mode::Fly), ("/mode/sim", Mode::Sim), ("/mode/config", Mode::Config)] {
		let nvs = nvs.clone();
		server.fn_handler(uri, Method::Post, move |req| -> anyhow::Result<()> {
			req.into_ok_response()?.write_all(format!("rebooting into {}\n", m.name()).as_bytes())?;
			reboot_soon(nvs.clone(), m);
			Ok(())
		})?;
	}

	server.fn_handler("/reboot", Method::Post, |req| -> anyhow::Result<()> {
		req.into_ok_response()?.write_all(b"rebooting\n")?;
		std::thread::spawn(|| {
			std::thread::sleep(Duration::from_millis(300));
			esp_idf_svc::hal::reset::restart();
		});
		Ok(())
	})?;

	Ok(server)
}


// Reboots a moment later so the HTTP reply still gets out
fn reboot_soon(nvs: EspDefaultNvsPartition, m: Mode) {
	std::thread::spawn(move || {
		std::thread::sleep(Duration::from_millis(500));
		modes::reboot_into(&nvs, m);
	});
}


// Answers mDNS A-record queries for HOSTNAME.local with our IPv4 address
fn mdns_responder(ip: Ipv4Addr) -> anyhow::Result<()> {
	let group = Ipv4Addr::new(224, 0, 0, 251);
	let sock = UdpSocket::bind("0.0.0.0:5353")?;
	sock.join_multicast_v4(&group, &Ipv4Addr::UNSPECIFIED)?;
	let mut buf = [0u8; 512];
	loop {
		let (n, src) = sock.recv_from(&mut buf)?;
		let Some((id, qname_end, qtype)) = parse_query(&buf[..n]) else { continue };
		if qtype != 1 && qtype != 255 {
			continue; // only A / ANY
		}
		let legacy = src.port() != 5353; // one-shot resolver: unicast reply, echo question
		let mut r: Vec<u8> = Vec::with_capacity(64);
		r.extend_from_slice(&(if legacy { id } else { 0 }).to_be_bytes());
		r.extend_from_slice(&0x8400u16.to_be_bytes()); // response, authoritative
		r.extend_from_slice(&(u16::from(legacy)).to_be_bytes()); // QDCOUNT
		r.extend_from_slice(&1u16.to_be_bytes()); // ANCOUNT
		r.extend_from_slice(&[0, 0, 0, 0]); // NS, AR
		if legacy {
			r.extend_from_slice(&buf[12..qname_end + 4]);
		}
		push_name(&mut r);
		r.extend_from_slice(&1u16.to_be_bytes()); // TYPE A
		r.extend_from_slice(&(if legacy { 0x0001u16 } else { 0x8001 }).to_be_bytes()); // IN (+cache flush)
		r.extend_from_slice(&120u32.to_be_bytes()); // TTL
		r.extend_from_slice(&4u16.to_be_bytes());
		r.extend_from_slice(&ip.octets());
		let dst = if legacy { src } else { (group, 5353).into() };
		let _ = sock.send_to(&r, dst);
	}
}


fn push_name(r: &mut Vec<u8>) {
	for label in [HOSTNAME, "local"] {
		r.push(label.len() as u8);
		r.extend_from_slice(label.as_bytes());
	}
	r.push(0);
}


// Returns (id, end of first question name, qtype) if the first question asks for us.
fn parse_query(p: &[u8]) -> Option<(u16, usize, u16)> {
	if p.len() < 12 || p[2] & 0x80 != 0 || u16::from_be_bytes([p[4], p[5]]) == 0 {
		return None; // too short, a response, or no questions
	}
	let mut i = 12;
	let mut labels: Vec<&[u8]> = Vec::new();
	loop {
		let l = *p.get(i)? as usize;
		if l == 0 {
			i += 1;
			break;
		}
		if l & 0xC0 != 0 {
			return None; // compression in the first question: not expected
		}
		labels.push(p.get(i + 1..i + 1 + l)?);
		i += 1 + l;
	}
	let ours = labels.len() == 2
		&& labels[0].eq_ignore_ascii_case(HOSTNAME.as_bytes())
		&& labels[1].eq_ignore_ascii_case(b"local");
	if !ours {
		return None;
	}
	let qtype = u16::from_be_bytes([*p.get(i)?, *p.get(i + 1)?]);
	Some((u16::from_be_bytes([p[0], p[1]]), i, qtype))
}
