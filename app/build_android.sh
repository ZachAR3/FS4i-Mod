#!/usr/bin/env bash
# Builds the Android APK, and installs it over wireless debugging when given a phone.
#   ./build_android.sh                  build only
#   ./build_android.sh <ip:port>        build + install
# The first run downloads Godot, its export templates and the Android SDK into .toolchain/.
# Needs: JDK 17, curl, unzip, python3, adb.
set -euo pipefail
cd "$(dirname "$0")"

TARGET="${1:-}"
GODOT_VER="4.5.1-stable"
CMDLINE_TOOLS="commandlinetools-linux-11076708_latest.zip"
TC="$PWD/.toolchain"
GODOT="$TC/Godot_v${GODOT_VER}_linux.x86_64"
SDK="${ANDROID_SDK_DIR:-$TC/android-sdk}"   # ANDROID_SDK_DIR=/path to use an existing SDK
TPL_DIR="$HOME/.local/share/godot/export_templates/${GODOT_VER/-/.}"
KS="$TC/debug.keystore"
APK="build/fsi4tx-debug.apk"

say() { printf '\n\033[1;36m==> %s\033[0m\n' "$*"; }
die() { printf '\033[1;31mERROR: %s\033[0m\n' "$*" >&2; exit 1; }
mkdir -p "$TC" build

# ---------- Java 17 ----------
JAVA_HOME="${JAVA_HOME:-}"
if [ -z "$JAVA_HOME" ]; then
  for d in /usr/lib/jvm/java-17-openjdk /usr/lib/jvm/java-17-openjdk-amd64 /usr/lib/jvm/java-17*; do
    [ -x "$d/bin/java" ] && JAVA_HOME="$d" && break
  done
fi
[ -n "$JAVA_HOME" ] && [ -x "$JAVA_HOME/bin/java" ] || die "JDK 17 not found (Arch: sudo pacman -S jdk17-openjdk)"
export JAVA_HOME PATH="$JAVA_HOME/bin:$PATH"

# ---------- Godot + export templates ----------
if [ ! -x "$GODOT" ]; then
  say "Downloading Godot $GODOT_VER"
  curl -fL -o "$TC/godot.zip" "https://github.com/godotengine/godot/releases/download/$GODOT_VER/Godot_v${GODOT_VER}_linux.x86_64.zip"
  unzip -o -q "$TC/godot.zip" -d "$TC" && rm "$TC/godot.zip"
fi
if [ ! -f "$TPL_DIR/android_source.zip" ]; then
  say "Downloading export templates (~1 GB, once)"
  curl -fL -o "$TC/templates.tpz" "https://github.com/godotengine/godot/releases/download/$GODOT_VER/Godot_v${GODOT_VER}_export_templates.tpz"
  mkdir -p "$TPL_DIR" && unzip -o -q "$TC/templates.tpz" -d "$TC/tpl" && cp -r "$TC/tpl/templates/." "$TPL_DIR/"
  rm -rf "$TC/templates.tpz" "$TC/tpl"
fi

# ---------- Android SDK (versions from Godot 4.5.1's android/build/config.gradle) ----------
export ANDROID_HOME="$SDK" ANDROID_SDK_ROOT="$SDK"
if [ -z "${ANDROID_SDK_DIR:-}" ]; then
  if [ ! -x "$SDK/cmdline-tools/latest/bin/sdkmanager" ]; then
    say "Downloading Android command-line tools"
    curl -fL -o "$TC/clt.zip" "https://dl.google.com/android/repository/$CMDLINE_TOOLS"
    mkdir -p "$SDK/cmdline-tools" && unzip -o -q "$TC/clt.zip" -d "$SDK/cmdline-tools"
    mv "$SDK/cmdline-tools/cmdline-tools" "$SDK/cmdline-tools/latest" && rm "$TC/clt.zip"
  fi
  if [ ! -d "$SDK/ndk/28.1.13356709" ]; then
    say "Installing SDK packages (accepting licences; NDK is ~1 GB, once)"
    yes | "$SDK/cmdline-tools/latest/bin/sdkmanager" --sdk_root="$SDK" --licenses >/dev/null || true
    "$SDK/cmdline-tools/latest/bin/sdkmanager" --sdk_root="$SDK" \
        "platform-tools" "platforms;android-35" "build-tools;35.0.0" "ndk;28.1.13356709"
  fi
fi
[ -f "$SDK/platforms/android-35/android.jar" ] || die "Android SDK at $SDK is incomplete"

# ---------- debug keystore ----------
[ -f "$KS" ] || keytool -genkeypair -keystore "$KS" -storepass android -alias androiddebugkey \
    -keypass android -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=Android Debug,O=Android,C=US" >/dev/null 2>&1

# ---------- Bluetooth plugin: android_plugin/ -> android/plugins/fsble.aar ----------
say "Building the FSBLE plugin"
P=build/plugin
rm -rf "$P" && mkdir -p "$P/classes" android/plugins
unzip -o -q -j "$TPL_DIR/android_source.zip" libs/debug/godot-lib.template_debug.aar -d "$P"
unzip -o -q "$P/godot-lib.template_debug.aar" classes.jar -d "$P/godot"
javac --release 8 -Xlint:-options -cp "$SDK/platforms/android-35/android.jar:$P/godot/classes.jar" \
    -d "$P/classes" $(find android_plugin/src -name '*.java')
jar cf "$P/classes.jar" -C "$P/classes" .
jar cfM android/plugins/fsble.aar -C android_plugin AndroidManifest.xml -C "$P" classes.jar
cp android_plugin/fsble.gdap android/plugins/

# ---------- editor settings: SDK / Java / keystore ----------
say "First headless run (creates editor settings + imports the project)"
"$GODOT" --headless --path . --editor --quit >/dev/null 2>&1 || true
SETTINGS=$(ls -t "$HOME"/.config/godot/editor_settings-4*.tres 2>/dev/null | head -1)
[ -n "$SETTINGS" ] || die "Godot editor settings file not found in ~/.config/godot"
python3 - "$SETTINGS" "$SDK" "$JAVA_HOME" "$KS" <<'PY'
import re, sys
path, sdk, java, ks = sys.argv[1:]
s = open(path).read()
want = {"export/android/android_sdk_path": sdk, "export/android/java_sdk_path": java,
        "export/android/debug_keystore": ks, "export/android/debug_keystore_user": "androiddebugkey",
        "export/android/debug_keystore_pass": "android"}
for k, v in want.items():
    line = f'{k} = "{v}"'
    if re.search(rf"^{re.escape(k)} = .*$", s, re.M):
        s = re.sub(rf"^{re.escape(k)} = .*$", line, s, flags=re.M)
    else:
        s = s.replace("[resource]\n", f"[resource]\n\n{line}\n", 1)
open(path, "w").write(s)
PY

say "Exporting APK (installs the Android build template, then Gradle; the first run downloads a lot)"
"$GODOT" --headless --path . --install-android-build-template --export-debug "Android" "$APK"
[ -f "$APK" ] || die "export failed (see the Gradle output above)"
ls -la "$APK"

# ---------- install over wireless debugging ----------
[ -n "$TARGET" ] || exit 0
say "Installing on $TARGET"
adb connect "$TARGET" | grep -qiE "connected to" || die "adb couldn't connect. If the phone was never paired with this PC:
  phone: Developer options > Wireless debugging > Pair device with pairing code
  PC:    adb pair <ip>:<pairing port> <code>     then run this again with the CONNECT port"
adb -s "$TARGET" install -r "$APK"
