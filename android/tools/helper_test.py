#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Drives the shell helper (org.tether.shell.Main) by hand, without the daemon.

Python 3 standard library only; the few protobuf messages of
proto/tether/v1/shell.proto are encoded and decoded by hand below.

What it does, in order:
  1. listens on 127.0.0.1, `adb reverse localabstract:<name> tcp:<port>`
  2. starts the helper through `adb shell`, token on stdin
  3. checks ShellConnect, prints ShellHello
  4. GrantRequest{apply=false} for all items (and --apply for the named ones)
  5. clipboard: ClipboardWatch on, then a *second* helper instance sets the
     clipboard, so the first one must report the change (set + listener + read)
  6. MirrorStart: saves the H.264 stream for --seconds, sends HOME, a tap in the
     top-left corner and an event with a stale frame size, toggles screen_off,
     asks for a key frame, MirrorStop
  7. DisplayPower off/on (with --display-power)
  8. closes stdin, waits for the helper to exit, removes the reverse

With --kill-while-off the helper is killed (SIGKILL) while the panel is forced off,
to check that the detached cleanup process switches it back on.

Usage: helper_test.py [-s SERIAL] [--out mirror.h264] [--seconds 5]
"""

import argparse
import os
import queue
import secrets
import socket
import struct
import subprocess
import sys
import threading
import time

PACKAGE = "org.tether.android"
CLASSPATH = "$(pm path " + PACKAGE + " | sed -n 's/^package://;/base\\.apk$/p')"

# ---- minimal protobuf ---------------------------------------------------------


def varint(n):
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        if n:
            out.append(b | 0x80)
        else:
            out.append(b)
            return bytes(out)


def f_varint(field, value):
    return varint(field << 3) + varint(int(value)) if value else b""


def f_bytes(field, data, always=False):
    if isinstance(data, str):
        data = data.encode()
    return varint(field << 3 | 2) + varint(len(data)) + data if (data or always) else b""


def f_float(field, value):
    return varint(field << 3 | 5) + struct.pack("<f", value) if value else b""


def decode(data):
    """-> {field: [values]}; varints as int, length-delimited as bytes, fixed32 as float."""
    out = {}
    i = 0
    while i < len(data):
        key = 0
        shift = 0
        while True:
            b = data[i]
            i += 1
            key |= (b & 0x7F) << shift
            shift += 7
            if not b & 0x80:
                break
        field, wire = key >> 3, key & 7
        if wire == 0:
            v = 0
            shift = 0
            while True:
                b = data[i]
                i += 1
                v |= (b & 0x7F) << shift
                shift += 7
                if not b & 0x80:
                    break
        elif wire == 2:
            n = 0
            shift = 0
            while True:
                b = data[i]
                i += 1
                n |= (b & 0x7F) << shift
                shift += 7
                if not b & 0x80:
                    break
            v = data[i:i + n]
            i += n
        elif wire == 5:
            v = struct.unpack("<f", data[i:i + 4])[0]
            i += 4
        elif wire == 1:
            v = struct.unpack("<q", data[i:i + 8])[0]
            i += 8
        else:
            raise ValueError("wire type %d" % wire)
        out.setdefault(field, []).append(v)
    return out


def one(msg, field, default=0):
    return msg.get(field, [default])[0]


def text(msg, field):
    return one(msg, field, b"").decode()


# ShellEnvelope field numbers
CONNECT, HELLO, RESULT = 1, 2, 3
MIRROR_START, MIRROR_CONFIGURE, MIRROR_STOP, MIRROR_ENDED = 10, 11, 12, 13
CLIPBOARD_WATCH, CLIPBOARD = 20, 21
GRANT_REQUEST, GRANT_RESULT = 30, 31
DISPLAY_POWER = 40
NAMES = {1: "connect", 2: "hello", 3: "result", 13: "mirror_ended", 21: "clipboard", 31: "grant_result"}


def envelope(field, body):
    return f_bytes(field, body, always=True)


def frame(body):
    return struct.pack(">I", len(body)) + body


def read_exact(sock, n):
    buf = bytearray()
    while len(buf) < n:
        chunk = sock.recv(n - len(buf))
        if not chunk:
            raise EOFError("connection closed")
        buf += chunk
    return bytes(buf)


def read_frame(sock):
    (n,) = struct.unpack(">I", read_exact(sock, 4))
    if n > 1 << 20:
        raise ValueError("frame too large")
    return decode(read_exact(sock, n))


def record(kind, payload):
    return struct.pack(">BI", kind, len(payload)) + payload


def input_key(action, keycode):
    return record(3, f_bytes(2, f_varint(1, action) + f_varint(2, keycode)))


def input_touch(action, x, y, fw, fh, pressure=1.0):
    body = (f_varint(1, action) + f_float(3, x) + f_float(4, y) + f_varint(5, fw) + f_varint(6, fh)
            + f_float(7, pressure))
    return record(3, f_bytes(1, body))


# ---- helper process -------------------------------------------------------------


class Helper:
    """One helper instance: reverse tunnel, adb shell process, control connection."""

    def __init__(self, adb, name, verbose=True, classpath=CLASSPATH):
        self.command = "CLASSPATH=%s exec app_process / org.tether.shell.Main %s" % (classpath, name)
        self.adb = adb
        self.name = name
        self.token = secrets.token_hex(16)
        self.listener = socket.socket()
        self.listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.listener.bind(("127.0.0.1", 0))
        self.listener.listen(4)
        self.listener.settimeout(20)
        self.port = self.listener.getsockname()[1]
        self.inbox = queue.Queue()
        self.verbose = verbose
        self.proc = None
        self.control = None
        self.hello = None

    def start(self):
        subprocess.run(self.adb + ["reverse", "localabstract:" + self.name, "tcp:%d" % self.port],
                       check=True, stdout=subprocess.DEVNULL)
        t0 = time.time()
        self.proc = subprocess.Popen(self.adb + ["shell", self.command],
                                     stdin=subprocess.PIPE, stderr=subprocess.PIPE, stdout=subprocess.PIPE)
        threading.Thread(target=self._stderr, daemon=True).start()
        self.proc.stdin.write((self.token + "\n").encode())
        self.proc.stdin.flush()
        self.control, first = self.accept()
        assert one(first, 2) == 1, "first connection must be CONTROL"
        env = read_frame(self.control)
        self.hello = decode(env[HELLO][0])
        self.startup = time.time() - t0
        threading.Thread(target=self._reader, daemon=True).start()
        return self.hello

    def accept(self):
        """Accepts one helper connection and checks its ShellConnect. -> (socket, connect dict)"""
        sock, _ = self.listener.accept()
        sock.settimeout(20)
        env = read_frame(sock)
        connect = decode(env[CONNECT][0])
        if text(connect, 1) != self.token:
            sock.close()
            raise RuntimeError("wrong token")
        sock.settimeout(None)
        return sock, connect

    def _stderr(self):
        for line in self.proc.stderr:
            if self.verbose:
                print("    [stderr %s] %s" % (self.name, line.decode(errors="replace").rstrip()))

    def _reader(self):
        try:
            while True:
                env = read_frame(self.control)
                for field, values in env.items():
                    self.inbox.put((field, decode(values[0])))
        except (EOFError, OSError):
            self.inbox.put((0, {}))

    def send(self, field, body):
        self.control.sendall(frame(envelope(field, body)))

    def expect(self, field, timeout=20):
        deadline = time.time() + timeout
        while True:
            try:
                got, msg = self.inbox.get(timeout=max(0.01, deadline - time.time()))
            except queue.Empty:
                raise TimeoutError("no %s within %ss" % (NAMES.get(field, field), timeout))
            if got == field:
                return msg
            if got == 0:
                raise EOFError("control connection closed while waiting for %s" % NAMES.get(field, field))
            print("    (skipped %s %r)" % (NAMES.get(got, got), msg))

    def stop(self, timeout=10):
        """Orderly end: close stdin, the helper must exit by itself."""
        code = None
        if self.proc and self.proc.poll() is None:
            try:
                self.proc.stdin.close()
            except OSError:
                pass
            try:
                code = self.proc.wait(timeout)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                code = "killed after timeout"
        elif self.proc:
            code = self.proc.returncode
        self.cleanup()
        return code

    def cleanup(self):
        subprocess.run(self.adb + ["reverse", "--remove", "localabstract:" + self.name],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        for s in (self.control, self.listener):
            try:
                if s:
                    s.close()
            except OSError:
                pass


def show_result(msg):
    return "ok" if one(msg, 2) else "FAILED %s" % text(msg, 3)


def panel_state(adb):
    """SurfaceFlinger's power mode of the physical display and the power manager's wakefulness."""
    out = subprocess.run(adb + ["shell", "dumpsys SurfaceFlinger | grep -m1 powerMode= ; "
                                "dumpsys power | grep -m1 mWakefulness="],
                         capture_output=True, text=True).stdout
    return " | ".join(line.strip() for line in out.splitlines() if line.strip())


def helper_processes(adb):
    out = subprocess.run(adb + ["shell", "ps -A -o PID,ARGS | grep '[o]rg.tether.shell' || true"],
                         capture_output=True, text=True).stdout
    return out.strip() or "none"


# ---- the run ----------------------------------------------------------------------


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("-s", "--serial")
    ap.add_argument("--out", default="mirror.h264")
    ap.add_argument("--seconds", type=float, default=5.0)
    ap.add_argument("--max-size", type=int, default=0)
    ap.add_argument("--bitrate", type=int, default=0)
    ap.add_argument("--max-fps", type=int, default=0)
    ap.add_argument("--apply", default="", help="comma-separated grant items to apply")
    ap.add_argument("--no-input", action="store_true")
    ap.add_argument("--no-screen-off", action="store_true")
    ap.add_argument("--no-clipboard", action="store_true")
    ap.add_argument("--display-power", action="store_true")
    ap.add_argument("--classpath", default=CLASSPATH,
                    help="APK on the phone to load the helper from (default: the installed app)")
    ap.add_argument("--resize", type=int, default=0, help="MirrorConfigure{max_size} mid-stream")
    ap.add_argument("--rotate-wait", type=float, default=0, help="extra seconds to rotate the phone by hand")
    ap.add_argument("--kill-while-off", action="store_true")
    args = ap.parse_args()
    adb = ["adb"] + (["-s", args.serial] if args.serial else [])

    helper = Helper(adb, "tether_test", classpath=args.classpath)
    second = None
    try:
        hello = helper.start()
        print("ShellHello after %.2fs:" % helper.startup)
        print("  protocol=%d helper_version=%d sdk=%d release=%s %s %s" % (
            one(hello, 1), one(hello, 2), one(hello, 3), text(hello, 4), text(hello, 5), text(hello, 6)))
        abilities = [a.decode() for a in hello.get(7, [])]
        print("  abilities=%s" % abilities)
        print("  display %dx%d rotation=%d dpi=%d" % (one(hello, 8), one(hello, 9), one(hello, 10), one(hello, 11)))

        # -- grants
        if "grants" in abilities:
            helper.send(GRANT_REQUEST, f_bytes(1, "g1"))
            result = helper.expect(GRANT_RESULT, 60)
            print("GrantResult (apply=false):")
            for raw in result.get(2, []):
                item = decode(raw)
                print("  %-26s %-5s %s" % (text(item, 1), bool(one(item, 2)), text(item, 3)))
            if args.apply:
                body = f_bytes(1, "g2") + b"".join(f_bytes(2, n) for n in args.apply.split(",")) + f_varint(3, 1)
                helper.send(GRANT_REQUEST, body + f_bytes(2, "no_such_item"))
                result = helper.expect(GRANT_RESULT, 60)
                print("GrantResult (apply=true):")
                for raw in result.get(2, []):
                    item = decode(raw)
                    print("  %-26s %-5s %s" % (text(item, 1), bool(one(item, 2)), text(item, 3)))

        # -- clipboard
        if "clipboard" in abilities and not args.no_clipboard:
            helper.send(CLIPBOARD_WATCH, f_varint(1, 1))
            time.sleep(0.5)
            own = "tether-own-%s" % secrets.token_hex(3)
            helper.send(CLIPBOARD, f_bytes(1, own))
            try:
                echo = helper.expect(CLIPBOARD, 1.5)
                print("clipboard: UNEXPECTED echo of our own set: %r" % text(echo, 1))
            except TimeoutError:
                print("clipboard: own set %r not echoed (correct)" % own)
            second = Helper(adb, "tether_test2", verbose=False, classpath=args.classpath)
            second.start()
            probe = "tether-clip-%s" % secrets.token_hex(3)
            second.send(CLIPBOARD, f_bytes(1, probe))
            try:
                got = helper.expect(CLIPBOARD, 5)
                print("clipboard: second helper set %r, watcher reported %r ts_ms=%d -> %s" % (
                    probe, text(got, 1), one(got, 2), "OK" if text(got, 1) == probe else "MISMATCH"))
            except TimeoutError:
                print("clipboard: FAILED, no change reported")
            print("  second helper exit: %s" % second.stop())
            second = None
            helper.send(CLIPBOARD_WATCH, b"")

        # -- mirror
        if "mirror.main" in abilities:
            # a mirror on a new display must be refused in M4.1
            helper.send(MIRROR_START, f_bytes(1, "r0") + f_bytes(2, "m0") + f_bytes(3, f_varint(1, 800), always=True))
            print("MirrorStart{new_display}: %s" % show_result(helper.expect(RESULT)))

            body = (f_bytes(1, "r1") + f_bytes(2, "m1") + f_varint(5, args.bitrate) + f_varint(6, args.max_fps)
                    + f_varint(7, args.max_size) + f_varint(10, 1))
            t0 = time.time()
            helper.send(MIRROR_START, body)
            mirror, connect = helper.accept()
            print("mirror connection: channel=%d ref_id=%s" % (one(connect, 2), text(connect, 3)))
            print("MirrorStart: %s (%.2fs)" % (show_result(helper.expect(RESULT)), time.time() - t0))
            helper.send(MIRROR_START, f_bytes(1, "r2") + f_bytes(2, "m2"))
            print("second MirrorStart: %s" % show_result(helper.expect(RESULT)))

            stats = {"packets": 0, "bytes": 0, "config": 0, "key": 0, "metas": [], "first": None, "last_pts": 0}
            size = {"w": 0, "h": 0}
            done = threading.Event()

            def reader():
                try:
                    with open(args.out, "wb") as out:
                        while True:
                            kind, n = struct.unpack(">BI", read_exact(mirror, 5))
                            payload = read_exact(mirror, n)
                            if kind == 1:
                                meta = decode(payload)
                                size["w"], size["h"] = one(meta, 2), one(meta, 3)
                                stats["metas"].append("codec=%d %dx%d rot=%d display=%d @%.2fs" % (
                                    one(meta, 1), size["w"], size["h"], one(meta, 4), one(meta, 5), time.time() - t0))
                            elif kind == 2:
                                pts, flags = struct.unpack(">QB", payload[:9])
                                if stats["first"] is None:
                                    stats["first"] = (time.time() - t0, flags, payload[9:14].hex())
                                stats["packets"] += 1
                                stats["bytes"] += n - 9
                                stats["config"] += flags & 1
                                stats["key"] += (flags >> 1) & 1
                                stats["last_pts"] = pts
                                out.write(payload[9:])
                except (EOFError, OSError):
                    pass
                done.set()

            threading.Thread(target=reader, daemon=True).start()
            time.sleep(1.0)
            w, h = size["w"], size["h"]
            if not args.no_input and "mirror.input" in abilities and w:
                mirror.sendall(input_touch(1, 3, 3, w + 2, h, 1.0) + input_touch(2, 3, 3, w + 2, h, 0))  # stale: dropped
                mirror.sendall(input_touch(1, 3, 3, w, h, 1.0))
                time.sleep(0.05)
                mirror.sendall(input_touch(2, 3, 3, w, h, 0))
                time.sleep(0.3)
                mirror.sendall(input_key(1, 3) + input_key(2, 3))  # KEYCODE_HOME
                print("input: sent stale tap, corner tap, HOME")
            time.sleep(0.7)
            before = stats["key"]
            helper.send(MIRROR_CONFIGURE, f_bytes(1, "m1") + f_varint(7, 1))
            time.sleep(1.0)
            print("request_keyframe: key frames %d -> %d" % (before, stats["key"]))
            if not args.no_screen_off and "mirror.screen_off" in abilities:
                helper.send(MIRROR_CONFIGURE, f_bytes(1, "m1") + f_varint(4, 1) + f_varint(5, 1))
                time.sleep(1.5)
                print("screen_off=true : %s" % panel_state(adb))
                if args.kill_while_off:
                    # SIGKILL on the phone: no shutdown code of the helper can run, only the
                    # detached cleanup process is left to restore the panel.
                    print("before kill     : %s" % helper_processes(adb).replace("\n", " ; "))
                    subprocess.run(adb + ["shell", "kill -9 $(ps -A -o PID,ARGS | grep '[o]rg.tether.shell.Main' "
                                                   "| awk '{print $1}')"])
                    time.sleep(4)
                    print("after kill      : %s" % panel_state(adb))
                    print("helper/cleanup processes left: %s" % helper_processes(adb))
                    return
                before_packets = stats["packets"]
                time.sleep(0.5)
                helper.send(MIRROR_CONFIGURE, f_bytes(1, "m1") + f_varint(4, 1))
                time.sleep(1.0)
                print("screen_off=false: %s (packets while off: +%d)" % (panel_state(adb), stats["packets"] - before_packets))
            if args.resize:
                metas = len(stats["metas"])
                helper.send(MIRROR_CONFIGURE, f_bytes(1, "m1") + f_varint(3, args.resize))
                time.sleep(1.5)
                print("max_size=%d: MirrorMeta count %d -> %d, config packets %d, key frames %d" % (
                    args.resize, metas, len(stats["metas"]), stats["config"], stats["key"]))
                if not args.no_input and size["w"]:
                    mirror.sendall(input_touch(1, 3, 3, size["w"], size["h"], 1.0) + input_touch(2, 3, 3, size["w"], size["h"], 0))
            remaining = args.seconds + args.rotate_wait - (time.time() - t0)
            if remaining > 0:
                time.sleep(remaining)
            helper.send(MIRROR_STOP, f_bytes(1, "m1"))
            ended = helper.expect(MIRROR_ENDED)
            print("MirrorEnded: mirror_id=%s reason=%s" % (text(ended, 1), text(ended, 2)))
            done.wait(5)
            print("mirror socket closed by helper: %s" % done.is_set())
            for m in stats["metas"]:
                print("  MirrorMeta %s" % m)
            if stats["first"]:
                print("  first video packet after %.2fs flags=%d starts %s" % stats["first"])
            print("  %d packets, %d bytes, %d config, %d key frames, last pts %.2fs -> %s" % (
                stats["packets"], stats["bytes"], stats["config"], stats["key"], stats["last_pts"] / 1e6, args.out))
            mirror.close()
            time.sleep(1.0)  # let the encoder thread log its summary

        # -- display power outside a mirror
        if args.display_power and "mirror.screen_off" in abilities:
            helper.send(DISPLAY_POWER, f_bytes(1, "p1"))
            print("DisplayPower{off}: %s" % show_result(helper.expect(RESULT)))
            time.sleep(1.5)
            print("  %s" % panel_state(adb))
            helper.send(DISPLAY_POWER, f_bytes(1, "p2") + f_varint(2, 1))
            print("DisplayPower{on}: %s" % show_result(helper.expect(RESULT)))
            time.sleep(1.0)
            print("  %s" % panel_state(adb))
    finally:
        if second:
            second.stop()
        t = time.time()
        code = helper.stop()
        print("helper exit after stdin close: %s (%.2fs)" % (code, time.time() - t))
        print("helper processes left on the phone: %s" % helper_processes(adb))


if __name__ == "__main__":
    sys.exit(main())
