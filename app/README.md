# FSi4-TX app (Godot 4.5)

Talks to the transmitter over Bluetooth LE (see `../PROTOCOL.md`). Pages: Live, Model, Radio, System.

- `Scripts/Main.gd`: the whole UI, built in code
- `Scripts/Link.gd`: the `Link` autoload, JSON lines to and from the transmitter
- `Scripts/TransportFsble.gd` + `android_plugin/`: our own Bluetooth plugin (FSBLE)
- `Scripts/UI/`: theme and custom widgets

## Building
```bash
./build_android.sh [phone ip:port]     # full build, installs over wireless debugging if given a phone
./quick_update.sh [--install]          # scripts / scenes only: patches the last full build
```
The full build downloads Godot, its export templates and the Android SDK into `.toolchain/`.
Changes to `android_plugin/` need the full build.

Desktop preview without a transmitter: run the project with `-- --demo`.

PC test without the app: `uv run --with bleak python ../tools/ble_client.py`
