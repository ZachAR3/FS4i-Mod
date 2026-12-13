# FS4i-Mod

Replaces the RF brain of a FlySky FS-i4 (also sold as the Reely HT-4) with an ESP32-C3. The ESP32 reads the stock
sticks over PPM, runs its own mixer and drives the radio's A7105 module directly (AFHDS 2A), so it still works with
the normal receivers. An Android app sets everything up over Bluetooth.

![The mod](Images/Mod.webp)

## Wiring
The board is an ESP32-C3 with the built in 0.42" OLED.

![Wiring guide](Images/WiringGuide.png)

- Power: a diode from the positive (top) leg of the power switch to 5V on the ESP32
- PPM: a jumper from the far right pin of the 3 pin trainer header to GPIO 3
- The 6 pin RF module header, left to right:

| Pad | ESP32-C3 |
|---|---|
| GND | GND |
| 3.3V | skip |
| SDIO | GPIO 4 |
| GIO1 | skip |
| SCK | GPIO 0 |
| SCS | GPIO 1 |

On the silkscreen it looks like SCK is the last pad, but it's flipped with SCS.

U5 (the stock chip that drove the RF module) is cut so it doesn't fight the ESP32.

**Never plug USB in while the transmitter battery is on.** On battery, update over Wi-Fi.

## Firmware
```bash
cd firmware
./fw.sh setup          # one time: toolchain, ldproxy, espflash
./fw.sh first          # first flash over USB
./fw.sh ota [host]     # build + upload over Wi-Fi, transmitter in CONFIG
./fw.sh mode fly       # back to FLY from CONFIG
```
Wi-Fi and update passwords go in `firmware/src/secrets.rs` (copy `secrets.rs.example`).

## Modes
- **FLY**: sticks -> mixer -> radio, the app works alongside
- **SIM**: radio off, the transmitter is a Bluetooth gamepad for simulators
- **CONFIG**: radio off, Wi-Fi on for firmware updates

Pick one with a power-on stick combo (see `firmware/src/config.rs`) or from the app's System page.
Ten quick presses of the bind button then one more to confirm binds a receiver, so does the app.

## App
<img src="Images/Live.png" width="24%"> <img src="Images/Model.png" width="24%"> <img src="Images/Radio.png" width="24%"> <img src="Images/System.png" width="24%">

```bash
cd app
./build_android.sh [phone ip:port]     # builds the APK, installs over wireless debugging if given a phone
```
Open it with the transmitter on and it connects by itself. Model has the airframe, channels, rates / expo,
flight modes, trims, throttle and timers, Radio has stick calibration and range check. More in `app/README.md`.

## Other files
- `PROTOCOL.md`: the app link (JSON lines over Bluetooth)
- `STOCK_RADIO.md` + `logs/`: what the stock radio sends, captured before U5 was cut
- `tools/`: PC test client for the Bluetooth link and the hop table script

## Credits
- [DIY-Multiprotocol-TX-Module](https://github.com/pascallanger/DIY-Multiprotocol-TX-Module): the AFHDS 2A code is adapted
  from its `AFHDS2A_a7105.ino` (A7105 register table, bind, hop channels, settings / failsafe packets)
- [EdgeTX](https://github.com/EdgeTX/edgetx) / OpenTX: the expo curve and some of the rate presets
- [esp-idf-svc](https://github.com/esp-rs/esp-idf-svc), [esp32-nimble](https://github.com/taks/esp32-nimble) and [Godot](https://github.com/godotengine/godot)

## License
`firmware/` is GPL-3.0-or-later since it builds on DIY-Multiprotocol-TX-Module, everything else is MIT.
