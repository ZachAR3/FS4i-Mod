#!/usr/bin/env bash
# Build + flash the Rust transmitter firmware.
#   ./fw.sh setup          one-time: pinned Rust toolchain + rust-src, ldproxy, espflash
#   ./fw.sh first          FIRST flash over USB: erases the chip, flashes, monitors
#   ./fw.sh usb            build + flash over USB, then serial console
#   ./fw.sh ota [host]     build + upload over Wi-Fi (transmitter in CONFIG mode)
#   ./fw.sh mode <fly|sim|config> [host]   switch mode over Wi-Fi (from CONFIG)
#   ./fw.sh log [host]     fetch the last FLY session log (CONFIG mode) into ../logs/
#   ./fw.sh monitor        serial console (commands: status, mode fly|sim|config, range on|off)
# PORT=/dev/ttyACM1 ./fw.sh usb   to use another serial port.
set -euo pipefail
cd "$(dirname "$0")"
# cargo install puts ldproxy/espflash here; Arch's rustup package doesn't add it to PATH
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
# Toolchain is pinned in rust-toolchain.toml (1.97.0). build-std is an unstable cargo
# feature, so allow it on this release toolchain:
export RUSTC_BOOTSTRAP=1
TOOLCHAIN="$(sed -n 's/^channel *= *"\(.*\)"/\1/p' rust-toolchain.toml)"

PORT="${PORT:-/dev/ttyACM0}"
ELF=target/riscv32imc-esp-espidf/release/fsi4-tx
BIN=target/fsi4-tx-ota.bin
# Bootloader built with this project (has app rollback enabled); espflash would otherwise use its own
BOOTLOADER=target/riscv32imc-esp-espidf/release/bootloader.bin

say() { printf '\n\033[1;36m==> %s\033[0m\n' "$*"; }
die() { printf '\033[1;31mERROR: %s\033[0m\n' "$*" >&2; exit 1; }

secrets() {
  [ -f src/secrets.rs ] || die "src/secrets.rs missing: copy src/secrets.rs.example and fill it in"
}

ota_pass() { sed -n 's/^pub const OTA_PASS: &str = "\(.*\)";/\1/p' src/secrets.rs; }

preflight() {
  command -v rustup >/dev/null || die "rustup not found. This build needs rustup (toolchain pinned in rust-toolchain.toml).
  Arch: sudo pacman -S rustup   (replaces the 'rust' package), then: ./fw.sh setup"
  local v; v="$(rustc --version 2>/dev/null || true)"
  [[ "$v" == "rustc $TOOLCHAIN "* ]] || die "rustc here is '$v', but this project is pinned to $TOOLCHAIN.
  Run ./fw.sh setup, and make sure RUSTUP_TOOLCHAIN isn't set (echo \$RUSTUP_TOOLCHAIN)."
  [ -d "$(rustc --print sysroot)/lib/rustlib/src/rust/library" ] || die "rust-src missing: rustup component add rust-src --toolchain $TOOLCHAIN"
  command -v ldproxy >/dev/null || die "ldproxy missing: ./fw.sh setup"
  command -v espflash >/dev/null || die "espflash missing: ./fw.sh setup"
  for t in git cmake ninja python3; do command -v $t >/dev/null || die "$t missing (Arch: sudo pacman -S git cmake ninja python)"; done
}

build() {
  preflight
  secrets
  say "Building (the first build downloads ESP-IDF: 15-30 min)"
  cargo build --release
}

case "${1:-}" in
  setup)
    say "Installing Rust $TOOLCHAIN + rust-src, ldproxy, espflash"
    rustup toolchain install "$TOOLCHAIN" --component rust-src
    cargo install ldproxy espflash
    echo "Also needed: git, python3 (with venv), cmake, ninja"
    ;;
  first)
    build
    say "Erasing the chip and flashing over USB"
    espflash erase-flash -p "$PORT"
    espflash flash -p "$PORT" --bootloader "$BOOTLOADER" --partition-table partitions.csv --monitor "$ELF"
    ;;
  usb)
    build
    espflash flash -p "$PORT" --bootloader "$BOOTLOADER" --partition-table partitions.csv --monitor "$ELF"
    ;;
  ota)
    build
    HOST="${2:-fsi4-tx.local}"
    espflash save-image --chip esp32c3 "$ELF" "$BIN"
    say "Uploading $(stat -c %s "$BIN") bytes to http://$HOST/ota"
    # -H "Expect:": ESP-IDF's httpd stalls on curl's "Expect: 100-continue" (upload then dies with 408)
    curl --fail-with-body -H "Expect:" --data-binary @"$BIN" -H "X-OTA-Pass: $(ota_pass)" "http://$HOST/ota"
    echo "The transmitter reboots into CONFIG. Back to FLY: ./fw.sh mode fly  (or power-cycle)"
    ;;
  mode)
    [ -n "${2:-}" ] || die "usage: ./fw.sh mode <fly|sim|config> [host]"
    curl --fail-with-body -X POST "http://${3:-fsi4-tx.local}/mode/$2"
    ;;
  log)
    HOST="${2:-fsi4-tx.local}"
    mkdir -p ../logs
    OUT="../logs/fly-$(date +%Y%m%d-%H%M%S).txt"
    curl --fail-with-body -s "http://$HOST/log" -o "$OUT"
    cat "$OUT"
    echo; echo "saved -> logs/$(basename "$OUT")"
    ;;
  monitor)
    espflash monitor -p "$PORT"
    ;;
  *)
    sed -n '2,11p' "$0"
    exit 1
    ;;
esac
