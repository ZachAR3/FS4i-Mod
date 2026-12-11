# App link protocol (Bluetooth LE)

Device name `FSi4-TX`. "Nordic UART"-style service (generic BLE terminal apps work too):

| | UUID | |
|---|---|---|
| service | `6e400001-b5a3-f393-e0a9-e50e24dcca9e` | |
| RX | `6e400002-b5a3-f393-e0a9-e50e24dcca9e` | app → transmitter, write |
| TX | `6e400003-b5a3-f393-e0a9-e50e24dcca9e` | transmitter → app, notify |

Every message is one JSON object followed by `\n`, split over as many writes/notifications as
needed (the transmitter uses MTU−3 bytes per notification). Active in FLY, SIM and CONFIG.
In SIM the transmitter is also a Bluetooth gamepad, Mode 2 gamepad layout: X/Y = rudder/throttle
(left stick), Rx/Ry = aileron/elevator (right stick), stick up = low end of Y/Ry; Z, Rz, Slider, Dial =
CH5..CH8; 8 buttons = AUX1..8 > 0. Sticks are sent after rates/expo/trims/throttle curve/cut but
before wing/tail mixing and channel assignment.

## Commands (app → transmitter)
| cmd | fields | reply |
|---|---|---|
| `hello` | | `{"t":"hello","fw","mode","model","models":[names]}` |
| `status` | | one status message (see below) |
| `stream` | `on` (bool) | status every 200 ms while connected (default on; back on with every new connection) |
| `list_models` | | `{"t":"models","names","active"}` |
| `get_model` | `idx`? (0..2, default active) | `{"t":"model","idx","model":{...}}` |
| `set_model` | `model`, `idx`? | applies live (active model) + saves; binding change restarts the radio |
| `reset_model` | | active model back to defaults (keeps nothing, incl. binding) |
| `select_model` | `idx` | switches model, restarts the radio with its binding |
| `get_radio` / `set_radio` | `radio` | stick calibration, BLE power, RF tuning. `set_radio` changes only the fields present in `radio` |
| `aux` | `n` 0..7, `v` -1000..1000 | virtual switch (default: 0=CH5, 1=CH6, 2=flight mode, 3=throttle cut) |
| `cal_start` / `cal_stop` | | stick calibration: move all sticks to their ends, centre, stop |
| `timer_reset` | `n` 0/1 | |
| `range` | `on` | range-check power |
| `bind` | | FLY only: bind a receiver in bind mode; new binding saved to the active model; `{"t":"bind","ok"}` |
| `mode` | `to`: fly/sim/config | reboots into that mode |
| `ppm_watch` | | bind-button test (`firmware/src/ppmwatch.rs`): `{"t":"ppm_watch","frames","now":{raw frame},"period_us":[min,max] since last call,"pins":[[gpio,level]],"events":[...since boot]}`. Also `ppm` on the USB console, GET /ppm in CONFIG |

Unsolicited `{"t":"ppm_evt","kind",...}` lines (all modes): `first` (first PPM frame after power-on),
`shape` (raw channel count / separator width / polarity / a pulse outside 900..2100 us changed),
`gap` (`gap_ms`: PPM came back after a pause), `lost` (no frame for 150 ms), `pin` (`gpio`,`level`:
spare GPIO 2/7/9/10 with pull-up changed; 9 is the board's BOOT button). Frame fields: `n`, `sep`
[min,max] us, `ch` (raw intervals, unfiltered), `period_us`, `first_hi`, `oor`. Each also shows on the
OLED for 3 s. Events from before the app connected are sent once it connects.
Bind button (`firmware/src/button.rs`; it shares the PPM net and pulls it LOW, so PPM stops while
pressed). Presses less than 0.6 s apart form a burst: 1 press = single press (the model's `button`),
10+ = arms a bind, started by one more press within 5 s (FLY only, within 2 min of power-on;
refused once the throttle has been raised since power-on), other counts are ignored. Each burst is reported as
`{"t":"ppm_evt","kind":"button","presses","gesture":"single"|"bind"|"ignored"}`. While held the last
sticks stay valid for up to 0.8 s, so a press isn't a lost signal. Status carries `"button"` (its value).
Model field `button`: `{"mode":"toggle"}` (±1000, flips), `{"mode":"cycle","steps":[...]}` (2..6
values, one per press), `{"mode":"pulse","ms":50..10000}` (+1000 for ms). Use it anywhere a source
goes as `{"src":"button"}` (channels, `fm_source`, mixes, logic, throttle cut).

Replies: `{"t":"ok","cmd"}` or `{"t":"err","cmd","msg"}` unless listed.

In FLY with the throttle stick up (raw throttle >= 1100 us) everything that stops the radio is
refused with `err`: `bind`, `probe`, `mode`, `select_model`, `reset_model`, and a `set_model` that
changes the active model's binding, `range` with `on: true`, `hop` / `rf` with any field (a bare
one only reads), `set_radio` with anything but `ble_dbm`, and `cal_start`. "Throttle up" also
needs the power-on throttle lock to be released. `ble_dbm` applies at once. An `idx` that is not a whole
number 0..2 is an `err` (absent or null = the active model).

## Status (`"t":"st"`)
`mode, model, name, fm, fm_name, raw[4] (PPM us), sticks[4] (per-mille), out[8] (us), aux[8],
ppm, armed, cut, range, pkts, timers[2] (s; negative = countdown overrun), cal, rx`
`rx` (telemetry on + receiver answering): `{v (RX volts), rssi (dBm), lq (%), age_ms, n}` or null.

`timing` (link health; counters are totals since boot, `*_max` are since the previous status):
| field | meaning | healthy |
|---|---|---|
| `late` / `skip` | packet slots that started > 4.6 ms after the previous one / catch-up slots dropped | not increasing |
| `gap_max` | longest packet interval, us | ~3850..4100 |
| `run_max` | longest packet preparation (slot start until ready to transmit), us; Bluetooth interrupts stretch it | ~550..1400 |
| `tx_off` / `tx_err_max` | packets sent > 60 us off the 3850 us transmit grid (total) / worst error, us | rare / < 60 |
| `mix_busy` | packets that repeated the previous outputs because the app link held the mixer | rare |
| `saves` | settings writes to flash; one can freeze the radio ~25 ms (expect `late`/`skip` to step with it) | only when saving |
| `ble_drops` | reply lines cut short because Bluetooth stayed out of buffers | 0 |
| `ppm_frames`, `ppm_bad`, `ppm_odd`, `ppm_rej`, `ppm_iv_max` | stick frames from the stock MCU: received, dropped, wrong channel count, bad pulse, longest interval (us) | bad/odd/rej not increasing, ~17500 |
| `ble_itvl` | connection interval of each Bluetooth link (1.25 ms units). SIM asks every link for 6 (7.5 ms) | SIM: 6 |

Text is UTF-8; the model name is cut to 16 bytes on a character boundary.

## Model JSON (abridged; `get_model` shows everything with current values)
- units: per-mille = -1000..1000 full stick/throw; % for rates/weights/endpoints; us for pulses
- `binding {tx_id, rx_id, hops[16], hop_offset}` (default = the stock FS-i4 binding)
- `wing` normal|flaperon (mixer results 0+4)|elevon (0+1), `tail` normal|v_tail (1+3)
- `ail_diff` %, `ail_to_rud` %, `flap_to_ele` %
- `flight_modes[1..3] {name, rates[ail,ele,rud]{rate,expo}, trims[4], flap}`, `fm_source` (source)
- `throttle {curve[5], cut (source), cut_us}`
- `mixes[..8] {name, src, dst 0..7, weight %, offset, when (source), curve[5]?}`
- `logic[..8] {name, op off|gt|lt|abs_gt|and|or, a, b, value}` → source `{"src":"logic","n"}`
- `channels[8]` (source): what receiver channel CH1..CH8 carries. `{"src":"out","n"}` is mixer
  result n (0 ail, 1 ele, 2 thr, 3 rud or the wing/tail mix replacing them, 4..7 free mixes),
  `{"src":"aux","n"}` puts a switch straight on the channel. Default: out 0..3 (AETR), aux 0, 1, 4, 5.
  Throttle cut and the power-on throttle lock hold every channel carrying `out 2` or `stick 2`.
  A model stored without `channels` gets `out 0..7`.
- `outputs[8] {reverse, subtrim us, min %, max %, speed_ms, failsafe us|null}`: servo settings per
  receiver channel
- `timers[2] {name, mode {"run":"off"|"always"|"throttle_above","pct"}, countdown_s}`
- `send_failsafe` (bool), `telemetry` (bool, experimental)
- sources: `{"src":"none"}`, `on`, `stick {n}`, `aux {n}`, `logic {n}`, `out {n}`
