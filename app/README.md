# FSi4-TX app (Godot 4.5)

Talks to the transmitter over Bluetooth LE (see `../PROTOCOL.md`). Pages: Live, Model, Radio, System.

- `Scenes/Main.tscn` + `Scripts/Main.gd`: the frame (header, nav, save bar) and the Link callbacks
- `Scenes/Pages/` + `Scripts/Pages/`: one scene and script per page, each builds its UI in code
- `Scripts/Globals.gd`: the `Globals` autoload, state shared between pages
- `Scripts/Tools.gd`: the `Tools` autoload, UI building blocks, toast, confirm, send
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
