// Pins, captured stock-link constants and tunables. See ../STOCK_RADIO.md.

// Pins (verified 2026-12-08). The main-board silkscreen has SCS and SCK swapped, these are the real signals
pub const PIN_A7105_SCS: u32 = 0; // pad labelled "SCK"
pub const PIN_A7105_SCK: u32 = 1; // pad labelled "SCS"
pub const PIN_A7105_SDIO: u32 = 4; // 3-wire, bidirectional
pub const PIN_PPM_IN: i32 = 3; // stock main MCU PPM (trainer header)
// OLED: SDA = GPIO5, SCL = GPIO6 (taken as typed pins in main.rs)

// Stock AFHDS 2A link (captured from U5)
pub const AFHDS2A_PERIOD_US: u64 = 3850; // measured 3850.06 us
pub const TX_ID: [u8; 4] = [0xC4, 0x2B, 0x04, 0x00];
pub const RX_ID: [u8; 4] = [0xFF, 0xFF, 0xFF, 0xFF];
pub const HOP_TABLE: [u8; 16] = [
	0x43, 0x5A, 0x4E, 0x71, 0x1A, 0x21, 0x36, 0x27, 0x7A, 0x65, 0x90, 0x7F, 0x12, 0x2D, 0x8C, 0x55,
];
// Receiver-side hop index of HOP_TABLE[0] for the stock binding (each packet carries the index
// of the NEXT hop). Found by sweeping: only 9 recovers instantly. New bindings use 0.
pub const HOP_INDEX_OFFSET: u8 = 9;
pub const A7105_TX_POWER: u8 = (3 << 3) | 7; // reg 0x28: PAC=3 TBG=7 (max)
pub const A7105_RANGE_POWER: u8 = 0x00; // PAC=0 TBG=0, for range checks

// PPM input (measured: idle HIGH, 400 us LOW separators)
// Anything longer than this is the frame sync (the real one is ~9 ms). 2500 us was too short:
// a full-deflection channel plus interrupt latency got taken for a sync and the servos stuck.
pub const PPM_SYNC_US: u32 = 4000;
pub const PPM_TIMEOUT_MS: u32 = 200;
pub const PPM_MAX_CH: usize = 8;
// Bind button (stock board): it pulls the PPM line LOW while pressed, so PPM stops.
// LOW with no frame for BUTTON_MIN_MS = pressed. While held the last sticks stay valid for at most
// BUTTON_HOLD_MAX_MS (a press in flight must not cut the throttle); after that it is a lost signal.
pub const BUTTON_MIN_MS: u32 = 40;
// ...and the line must have stayed LOW this long (PPM separators are 400 us)
pub const BUTTON_LOW_MS: u32 = 20;
// The line is sampled this often (ppm.rs timer)
pub const BUTTON_SAMPLE_MS: u32 = 4;
// Samples further apart than this restart that count (a stall could hide HIGH time between them)
pub const BUTTON_SAMPLE_GAP_MS: u32 = 12;
// A release is final once a good frame arrived (14-35 ms after release) or this long after the line
// went HIGH; LOW for BUTTON_LOW_MS again before that is the same press. The sticks stay held until then.
pub const BUTTON_RELEASE_MS: u32 = 60;
// HIGH this long between two LOWs = two presses, shorter = a bounce of one press
pub const BUTTON_UP_MS: u32 = 15;
// Taps measured 165-325 ms. Kept short because a stock MCU that dies with its PPM pin LOW looks the
// same as a held button: the sticks (throttle too) are then held this long instead of PPM_TIMEOUT_MS
// (plus up to BUTTON_RELEASE_MS when the line went HIGH just before the limit)
pub const BUTTON_HOLD_MAX_MS: u32 = 800;
// Presses closer together than this count as one burst (single press = burst of 1)
pub const BUTTON_GAP_MS: u32 = 600;
// A burst of at least this many presses starts a bind (FLY, on the ground)
pub const BIND_PRESSES: u32 = 10;
// ...and only after one more single press within this (OLED: "BIND? press once to confirm")
pub const BIND_CONFIRM_MS: u32 = 5000;
// ...and only this long after a real power-on (not a reboot, mode switch or crash restart) and
// before the throttle was raised: a bench action
pub const BIND_WINDOW_S: u32 = 120;

// Stock PPM order (Mode 2)
pub const CH_AIL: usize = 0;
pub const CH_ELE: usize = 1;
pub const CH_THR: usize = 2;
pub const CH_RUD: usize = 3;

// FLY holds throttle at the cut value until the raw throttle stick has been below this once
pub const THROTTLE_SAFE_MAX: u16 = 1100;

// Power-on stick combos (raw PPM values)
// Throttle LO, elevator at either end, then (independent of channel directions):
//   CONFIG: rudder and aileron at OPPOSITE raw ends (sticks mirrored: both inward or both outward)
//   SIM:    rudder and aileron at the SAME raw end  (both sticks pointing the same way)
pub const COMBO_LO: u16 = 1150;
pub const COMBO_HI: u16 = 1850;
pub const COMBO_HOLD_MS: u32 = 1500;
// The stock MCU runs its own start-up (beeps, throttle check) before PPM appears
pub const PPM_BOOT_WAIT_MS: u32 = 3000;
// After PPM appears, a combo may be started within this window
pub const COMBO_WINDOW_MS: u32 = 2000;

// Diagnostics
// Saves the FLY link log to flash every 5 s (GET /log in CONFIG). Each save drops ~6 packets,
// so only turn it on while debugging.
pub const FLIGHT_LOG_TO_FLASH: bool = false;
