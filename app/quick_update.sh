#!/usr/bin/env bash
# Fast path for script / scene changes: exports the game files and swaps them into the last
# APK from ./build_android.sh, then re-signs it. No Gradle, no network.
#   ./quick_update.sh [--install]
# Changes to android_plugin/ or the export preset need a full ./build_android.sh.
set -euo pipefail
cd "$(dirname "$0")"
TC=.toolchain
GODOT=$TC/Godot_v4.5.1-stable_linux.x86_64
BT=$(ls -d $TC/android-sdk/build-tools/* | sort -V | tail -1)
BASE=build/fsi4tx-debug.apk
OUT=build/fsi4tx-quick.apk
W=build/quick
[ -f "$BASE" ] || { echo "run ./build_android.sh first"; exit 1; }
rm -rf "$W" && mkdir -p "$W"
"$GODOT" --headless --path . --export-pack "Android" "$W/files.zip" >/dev/null 2>&1
python3 - "$BASE" "$W/files.zip" "$W/base.apk" <<'PY'
import sys, zipfile, struct, hashlib
base, files, out = sys.argv[1:]
with zipfile.ZipFile(files) as zf:
    new = {"assets/" + i.filename: zf.read(i) for i in zf.infolist() if not i.is_dir()}
with zipfile.ZipFile(base) as zi, zipfile.ZipFile(out, "w") as zo:
    # assets.sparsepck indexes every game file with its size and MD5, so rebuild it for the new files
    sp = zi.read("assets/assets.sparsepck")
    d = bytearray(sp[:struct.unpack_from("<Q", sp, 32)[0]]) + struct.pack("<I", len(new))
    for n, data in new.items():
        path = n[len("assets/"):].encode()
        path += b"\0" * (-len(path) % 4)
        d += struct.pack("<I", len(path)) + path
        d += struct.pack("<QQ", 0, len(data)) + hashlib.md5(data).digest() + struct.pack("<I", 0)
    new["assets/assets.sparsepck"] = bytes(d)
    for i in zi.infolist():
        signature = i.filename.startswith("META-INF/") and i.filename.split(".")[-1] in ("SF", "RSA", "MF")
        if i.filename not in new and not signature:
            zo.writestr(i, zi.read(i), compress_type=i.compress_type)
    for n, data in new.items():
        # Godot's asset reader needs deflated entries
        zo.writestr(zipfile.ZipInfo(n, (1981, 1, 1, 1, 1, 0)), data, compress_type=zipfile.ZIP_DEFLATED)
PY
"$BT/zipalign" -f -p 4 "$W/base.apk" "$W/aligned.apk"
"$BT/apksigner" sign --ks $TC/debug.keystore --ks-pass pass:android --ks-key-alias androiddebugkey --out "$OUT" "$W/aligned.apk"
ls -la "$OUT"
if [ "${1:-}" = "--install" ]; then adb install -r "$OUT"; fi
