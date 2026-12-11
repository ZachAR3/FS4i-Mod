#!/usr/bin/env python3
"""PC test client for the transmitter's Bluetooth app link (see PROTOCOL.md).

  uv run --with bleak python tools/ble_client.py            # live status + command prompt
  uv run --with bleak python tools/ble_client.py --raw      # print every JSON line as received

Commands at the prompt (or type raw JSON starting with '{'):
  hello | status | stream on|off | models | select N | model [N] | save FILE | push FILE [N]
  aux N VALUE (-1000..1000) | fm 1|2|3 | cut on|off | range on|off | timer_reset N
  cal start | cal stop | radio | bind | mode fly|sim|config | reset_model | quit
"""
import argparse
import asyncio
import json
import sys

from bleak import BleakClient, BleakScanner

NAME = "FSi4-TX"
RX = "6e400002-b5a3-f393-e0a9-e50e24dcca9e"  # app -> transmitter (write)
TX = "6e400003-b5a3-f393-e0a9-e50e24dcca9e"  # transmitter -> app (notify)


class Link:
    def __init__(self, client, raw):
        self.c = client
        self.raw = raw
        self.buf = b""
        self.last_model = None

    def on_notify(self, _h, data: bytearray):
        self.buf += bytes(data)
        while b"\n" in self.buf:
            line, self.buf = self.buf.split(b"\n", 1)
            self.on_line(line.decode(errors="replace"))

    def on_line(self, line):
        if self.raw:
            print(line)
            return
        try:
            m = json.loads(line)
        except json.JSONDecodeError:
            print("?", line)
            return
        t = m.get("t")
        if t == "st":
            rx = m.get("rx")
            rxs = f" rx {rx['v']:.2f}V rssi {rx['rssi']} lq {rx['lq']}%" if rx else ""
            sys.stdout.write(
                f"\r{m['mode']} {m['name']} FM{m['fm'] + 1} ppm={'ok' if m['ppm'] else 'LOST'} "
                f"armed={m['armed']} cut={m['cut']} out={m['out'][:6]} t={m['timers']}{rxs}      ")
            sys.stdout.flush()
        elif t == "model":
            self.last_model = m
            print("\n" + json.dumps(m, indent=1))
        else:
            print("\n" + json.dumps(m))

    async def send(self, obj):
        data = (json.dumps(obj, separators=(",", ":")) + "\n").encode()
        size = max(20, (self.c.mtu_size or 23) - 3)
        for i in range(0, len(data), size):
            await self.c.write_gatt_char(RX, data[i:i + size], response=True)


def parse(cmd, link):
    p = cmd.split()
    if not p:
        return None
    c, a = p[0], p[1:]
    if cmd.startswith("{"):
        return json.loads(cmd)
    if c in ("hello", "status", "reset_model", "bind"):
        return {"cmd": c}
    if c == "models":
        return {"cmd": "list_models"}
    if c == "radio":
        return {"cmd": "get_radio"}
    if c == "stream":
        return {"cmd": "stream", "on": a[:1] != ["off"]}
    if c == "select":
        return {"cmd": "select_model", "idx": int(a[0]) - 1}
    if c == "model":
        return {"cmd": "get_model", **({"idx": int(a[0]) - 1} if a else {})}
    if c == "save":
        if not link.last_model:
            print("run 'model' first")
            return None
        json.dump(link.last_model["model"], open(a[0], "w"), indent=1)
        print("saved", a[0])
        return None
    if c == "push":
        m = json.load(open(a[0]))
        return {"cmd": "set_model", "model": m, **({"idx": int(a[1]) - 1} if len(a) > 1 else {})}
    if c == "aux":
        return {"cmd": "aux", "n": int(a[0]), "v": int(a[1])}
    if c == "fm":
        return {"cmd": "aux", "n": 2, "v": {"1": -1000, "2": 0, "3": 1000}[a[0]]}
    if c == "cut":
        return {"cmd": "aux", "n": 3, "v": 1000 if a[:1] == ["on"] else -1000}
    if c == "range":
        return {"cmd": "range", "on": a[:1] == ["on"]}
    if c == "timer_reset":
        return {"cmd": "timer_reset", "n": int(a[0]) if a else 0}
    if c == "cal":
        return {"cmd": "cal_start" if a[:1] == ["start"] else "cal_stop"}
    if c == "mode":
        return {"cmd": "mode", "to": a[0]}
    print(__doc__)
    return None


async def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--raw", action="store_true")
    ap.add_argument("--address", help="skip scanning")
    args = ap.parse_args()

    addr = args.address
    if not addr:
        print(f"scanning for {NAME} ...")
        dev = await BleakScanner.find_device_by_name(NAME, timeout=15)
        if not dev:
            sys.exit(f"{NAME} not found (transmitter on? Bluetooth on?)")
        addr = dev.address
    async with BleakClient(addr) as client:
        link = Link(client, args.raw)
        await client.start_notify(TX, link.on_notify)
        print(f"connected to {addr} (MTU {client.mtu_size}). Type 'help' for commands.")
        await link.send({"cmd": "hello"})
        loop = asyncio.get_running_loop()
        while True:
            line = (await loop.run_in_executor(None, sys.stdin.readline)).strip()
            if line in ("quit", "exit"):
                break
            try:
                obj = parse(line, link)
            except (ValueError, IndexError, KeyError, OSError) as e:
                print("error:", e)
                continue
            if obj:
                await link.send(obj)


if __name__ == "__main__":
    try:
        asyncio.run(main())
    except KeyboardInterrupt:
        pass
