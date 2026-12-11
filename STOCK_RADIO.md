# Stock FS-i4 (Reely HT-4) radio link, captured before cutting U5 (2026-12-08)

Source logs: `logs/spi_decode-*.txt`, `logs/afhds2a_hops-20261208-233528.txt`

## Protocol: FlySky AFHDS 2A
- Packet period: **3850.06 us** (measured over 15 s, 400 samples, zero phase error)
- Per packet, U5 does: `WR 0F <hop channel>` → `WR 05 <37-byte packet>` → strobe `D0` (TX)
- Packet (37 bytes), type 0x58 = sticks:
  | bytes | value |
  |---|---|
  | 0 | 0x58 (packet type) |
  | 1-4 | **TX ID: C4 2B 04 00** |
  | 5-8 | RX ID: FF FF FF FF (as sent by the stock TX) |
  | 9-36 | 14 channels, uint16 little-endian, us (CH5-14 = 1500) |
- Example: `58 C4 2B 04 00 FF FF FF FF DA 05 D2 05 92 06 10 06 DC 05 DC 05 DC 05 ...`

## Hop table (16 channels, A7105 channel register values, transmit order)
`43 5A 4E 71 1A 21 36 27 7A 65 90 7F 12 2D 8C 55`
C: `{0x43, 0x5A, 0x4E, 0x71, 0x1A, 0x21, 0x36, 0x27, 0x7A, 0x65, 0x90, 0x7F, 0x12, 0x2D, 0x8C, 0x55}`
(Cyclic: the starting index doesn't matter, the order does.)

## Wiring (ESP32-C3 ↔ FS-HF030B header). NOTE: board silkscreen has SCS/SCK swapped
| ESP32-C3 | pad label | real signal |
|---|---|---|
| GPIO0 | "SCK" | SCS (chip select) |
| GPIO1 | "SCS" | SCK |
| GPIO4 | "SDIO" | SDIO (3-wire, bidirectional) |
| GPIO3 | PPM header | stock 4ch PPM in: idle HIGH, 400 us LOW separators, ~17.5 ms frame |
| GPIO7 | GIO1 | not wired |

## Full traffic survey (logs/afhds2a_survey-*.txt, 150 complete packet cycles)
Every cycle is exactly these 4 transactions, nothing else:
`E0` (RST_WRPTR) · `WR 0F <hop ch>` · `WR 05 <37 bytes>` · `D0` (TX)
- Only packet type 0x58 seen (no failsafe/settings packets in normal running)
- No reads, no RX strobe: the stock TX never listens for telemetry
- No other register writes during normal running
- The 13th channel word read `DC 55` (0x55DC): its top nibble is NOT channel data. AFHDS 2A
  carries the index of the NEXT hop channel there (payload byte 34, bits 4-7; DIY-Multiprotocol
  does the same). Sending it constant made the receiver lose sync every packet (~2 s updates).
  The firmware fills it in per packet. Receiver-side index of our HOP_TABLE[0] = **9**
  (found 2026-12-09 by sweeping with simulated dropouts: only 9 recovered instantly).
  Hop table in the receiver's numbering (index 0..15):
  `27 7A 65 90 7F 12 2D 8C 55 43 5A 4E 71 1A 21 36`

## Not captured (impossible: ESP32 and TX share the 5 V rail, so U5 always initialises
## the A7105 before the ESP32 has booted)
- U5's power-up A7105 register setup. Use the open-source AFHDS 2A A7105 init instead,
  then verify the link against the bound receiver.

## Bind button (measured 2026-12-11 with firmware/src/ppmwatch.rs)
- Press while running: the PPM frame in progress is cut off and the line stays LOW (the
  frame after the pause starts with a HIGH level) for as long as the button is held: 165-325 ms for
  taps, 4.8 s for a long hold. Normal 4-channel frames resume after release. No other change
  (channel values, separators and frame period are unchanged before and after).
- Power-on with bind held (stock bind mode, the main MCU then waits for something): no PPM
  edges at all (ppm_frames 0, no partial frames). The static level isn't recorded yet; it is
  probably held LOW, the same as a press.
- The main MCU's "bind done" input is unknown: with U5 cut, nothing answers it.
