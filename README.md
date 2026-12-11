# FS4ITransmitter

Replacement RF brain for a FlySky FS-i4 / Reely HT-4: an ESP32-C3 reads the stock sticks (PPM),
runs its own mixer and drives the radio's A7105 module directly (AFHDS 2A). An Android app
configures it over Bluetooth.

## Layout
- `firmware/`: the ESP32-C3 firmware (Rust, ESP-IDF). `fw.sh` builds and flashes it
- `app/`: the Android app (Godot 4, plus a small Java Bluetooth plugin)
- `tools/ble_client.py`: PC test client for the Bluetooth link
- `tools/analyze_hops.py`: rebuilds the hop table from `logs/afhds2a_hops-*.txt`
- `logs/`: captures of the stock radio from before U5 was cut (can't be redone). `fw.sh log` saves FLY session logs here too
- `PROTOCOL.md`: the app link (JSON lines over Bluetooth)
- `STOCK_RADIO.md`: what the stock radio sends, and the wiring

## Modes
- **FLY**: sticks -> mixer -> radio. The app link runs alongside
- **SIM**: radio off, the transmitter is a Bluetooth gamepad for simulators
- **CONFIG**: radio off, Wi-Fi on for firmware updates

Pick one with a power-on stick combo (see `firmware/src/config.rs`) or from the app's System page.

## Firmware
```bash
cd firmware
./fw.sh setup          # one time: toolchain, ldproxy, espflash
./fw.sh ota [host]     # build + upload over Wi-Fi, transmitter in CONFIG
./fw.sh usb            # build + flash over USB
./fw.sh mode fly       # back to FLY from CONFIG
```
Wi-Fi and update passwords live in `firmware/src/secrets.rs` (copy `secrets.rs.example`).

**Never plug USB in while the transmitter battery is on.** On battery, update over Wi-Fi.

## Wiring
| GPIO | Goes to |
|---|---|
| 0 | A7105 SCS (the pad labelled "SCK": the silkscreen has the two swapped) |
| 1 | A7105 SCK (the pad labelled "SCS") |
| 4 | A7105 SDIO |
| 3 | stock PPM in |
| 5, 6 | onboard OLED |

## App
See `app/README.md`.

## License
GPL-3.0-or-later (the A7105 register table comes from DIY-Multiprotocol-TX-Module).
