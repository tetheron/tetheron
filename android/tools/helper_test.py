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

M4.2 modes (each starts its own helper and replaces the run above):
  --app PACKAGE     app mirror on a new virtual display: start the app there, save the
                    stream, type --type TEXT / --text TEXT / --paste TEXT, tap --tap X,Y,
                    resize (--app-resize WxH), StartApp of the same package on the main
                    display (--start-main), then either wait for app_closed
                    (--close-with-back) or MirrorStop. --snapshot writes the last frame
                    as PNG (needs ffmpeg). --trials N measures typing reliability on the
                    calculator by comparing decoded frames.
  --audio           AudioStart for each source the helper lists (or --audio-source N),
                    --seconds each, saved as <out>-<source>.opus (Ogg), with packet stats.
  --hold SECONDS    keep the app mirror open that long before ending (manual checks).

M4.3 mode:
  --camera          starts the helper with `only=camera` (no display, clipboard or audio
                    probing), prints CameraList, then CameraStart for --seconds: counts
                    packets and bytes, checks flags and PTS, reads the frame size from the
                    SPS, asks for a key frame, changes the bitrate, CameraStop. Payloads are
                    dropped as they are read; nothing is written to disk.
                    --camera-list-only, --camera-device ID, --camera-facing front|back,
                    --camera-size WxH, --camera-fps N, --camera-torch, --camera-zoom F,
                    --camera-close-socket (end by closing the connection),
                    --camera-preempt (a second helper opens the same camera: the first
                    must report camera_disconnected), --camera-kill (kill -9 the helper
                    while capturing), --camera-restart (CameraStop directly followed by a
                    CameraStart of the other facing).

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
START_APP = 50
AUDIO_START, AUDIO_STOP, AUDIO_ENDED = 60, 61, 62
CAMERA_LIST_REQUEST, CAMERA_LIST, CAMERA_START, CAMERA_CONFIGURE, CAMERA_STOP, CAMERA_ENDED = 70, 71, 72, 73, 74, 75
NAMES = {1: "connect", 2: "hello", 3: "result", 13: "mirror_ended", 21: "clipboard", 31: "grant_result",
         62: "audio_ended", 71: "camera_list", 75: "camera_ended"}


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


def input_text(text):
    return record(3, f_bytes(4, f_bytes(1, text)))


def input_paste(text):
    return record(3, f_bytes(5, f_bytes(1, text)))


KEYCODES = {"0": 7, "1": 8, "2": 9, "3": 10, "4": 11, "5": 12, "6": 13, "7": 14, "8": 15, "9": 16,
            "+": 81, "-": 69, "*": 17, "/": 76, "=": 70, ".": 56, "\n": 66, "\b": 67, "<": 4, "?": 84}  # "<" BACK, "?" SEARCH


def input_keys(text):
    """Key down/up per character (digits and calculator operators; "<" is BACK)."""
    return b"".join(input_key(1, KEYCODES[c]) + input_key(2, KEYCODES[c]) for c in text)


# ---- Ogg Opus writer (for checking captured audio with ffprobe / gst) -------------

_CRC = []
for _i in range(256):
    _r = _i << 24
    for _ in range(8):
        _r = ((_r << 1) ^ 0x04C11DB7) & 0xFFFFFFFF if _r & 0x80000000 else (_r << 1) & 0xFFFFFFFF
    _CRC.append(_r)


def _ogg_page(serial, seq, granule, packet, flags):
    segments = [255] * (len(packet) // 255) + [len(packet) % 255]
    head = struct.pack("<4sBBqIIIB", b"OggS", 0, flags, granule, serial, seq, 0, len(segments)) + bytes(segments)
    crc = 0
    for b in head + packet:
        crc = ((crc << 8) & 0xFFFFFFFF) ^ _CRC[((crc >> 24) ^ b) & 0xFF]
    return head[:22] + struct.pack("<I", crc) + head[26:] + packet


def opus_samples(packet):
    """Samples at 48 kHz in one Opus packet, from its TOC byte (RFC 6716 section 3.1)."""
    toc = packet[0]
    config = toc >> 3
    if config < 12:
        size = (480, 960, 1920, 2880)[config & 3]
    elif config < 16:
        size = (480, 960)[config & 1]
    else:
        size = (120, 240, 480, 960)[config & 3]
    code = toc & 3
    count = 1 if code == 0 else 2 if code < 3 else (packet[1] & 0x3F if len(packet) > 1 else 0)
    return size * count


def write_ogg_opus(path, head, packets):
    serial = 0x74657468
    preskip = struct.unpack_from("<H", head, 10)[0] if len(head) >= 12 else 0
    with open(path, "wb") as out:
        out.write(_ogg_page(serial, 0, 0, head, 2))
        tags = b"OpusTags" + struct.pack("<I", 6) + b"tether" + struct.pack("<I", 0)
        out.write(_ogg_page(serial, 1, 0, tags, 0))
        granule = preskip
        for i, pkt in enumerate(packets):
            granule += opus_samples(pkt)
            out.write(_ogg_page(serial, i + 2, granule, pkt, 4 if i == len(packets) - 1 else 0))


class MirrorReader:
    """Reads a MIRROR connection in a thread: saves the Annex-B stream, keeps the metas."""

    def __init__(self, sock, path, t0):
        self.sock, self.path, self.t0 = sock, path, t0
        self.metas, self.size, self.display_id = [], (0, 0), -1
        self.packets = self.bytes = self.config = self.key = 0
        self.first = None
        self.config_data = b""
        self.key_offset = 0
        self.written = 0
        self.done = threading.Event()
        threading.Thread(target=self._run, daemon=True).start()

    def _run(self):
        try:
            with open(self.path, "wb") as out:
                while True:
                    kind, n = struct.unpack(">BI", read_exact(self.sock, 5))
                    payload = read_exact(self.sock, n)
                    if kind == 1:
                        meta = decode(payload)
                        self.size = (one(meta, 2), one(meta, 3))
                        self.display_id = one(meta, 5)
                        self.metas.append("codec=%d %dx%d rot=%d display=%d @%.2fs" % (
                            one(meta, 1), self.size[0], self.size[1], one(meta, 4), one(meta, 5),
                            time.time() - self.t0))
                    elif kind == 2:
                        flags = payload[8]
                        if self.first is None:
                            self.first = time.time() - self.t0
                        self.packets += 1
                        self.bytes += n - 9
                        self.config += flags & 1
                        self.key += (flags >> 1) & 1
                        if flags & 1:
                            self.config_data = payload[9:]
                        if flags & 2:
                            self.key_offset = self.written
                        out.write(payload[9:])
                        out.flush()
                        self.written += n - 9
        except (EOFError, OSError):
            pass
        self.done.set()

    def tail(self):
        """Path of a short file: codec config + everything from the last key frame (quick to decode)."""
        path = self.path + ".tail"
        with open(self.path, "rb") as f:
            f.seek(self.key_offset)
            data = f.read()
        with open(path, "wb") as f:
            f.write(self.config_data + data)
        return path

    def wait_packets(self, more=1, timeout=5.0):
        target = self.packets + more
        deadline = time.time() + timeout
        while self.packets < target and time.time() < deadline:
            time.sleep(0.05)

    def summary(self):
        for m in self.metas:
            print("  MirrorMeta %s" % m)
        print("  %d packets, %d bytes, %d config, %d key frames, first after %s -> %s" % (
            self.packets, self.bytes, self.config, self.key,
            "%.2fs" % self.first if self.first is not None else "never", self.path))


def snapshot(h264, png):
    """Last decodable frame of the capture as PNG."""
    r = subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-i", h264, "-update", "1", "-q:v", "2", png],
                       capture_output=True, text=True)
    print("  snapshot %s: %s" % (png, "ok" if r.returncode == 0 and os.path.exists(png) else r.stderr.strip()[-200:]))


def last_frame_gray(h264):
    """Last frame of the capture as 8-bit gray pixels (bytes), via ffmpeg (PGM, overwritten per frame)."""
    pgm = h264 + ".pgm"
    r = subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-i", h264, "-update", "1", "-pix_fmt", "gray", pgm],
                       capture_output=True)
    if r.returncode != 0 or not os.path.exists(pgm):
        return b""
    with open(pgm, "rb") as f:
        data = f.read()
    os.remove(pgm)
    # "P5\n<w> <h>\n255\n" then the pixels
    parts = data.split(b"\n", 3)
    return parts[3] if len(parts) == 4 and parts[0] == b"P5" else b""


def region_differs(a, b, width, rows):
    """Share of pixels in the given rows that differ clearly between two gray frames."""
    lo, hi = rows[0] * width, rows[1] * width
    if len(a) < hi or len(b) < hi:
        return 1.0
    return sum(1 for x, y in zip(a[lo:hi], b[lo:hi]) if abs(x - y) > 48) / float(hi - lo)


def app_tasks(adb, package):
    """Display headers and the tasks of one package only (never other apps' tasks)."""
    out = subprocess.run(adb + ["shell", "dumpsys activity activities"], capture_output=True, text=True).stdout
    lines, display = [], ""
    for line in out.splitlines():
        t = line.strip()
        if t.startswith("Display #"):
            display = t.split(" ")[1]
        elif line.startswith("  * Task{") and package in t:  # top-level tasks of the display section only
            lines.append("display %s: visible=%s" % (display, "visible=true" in t))
    return "; ".join(lines) or "no task"


def main_top_is_launcher(adb):
    out = subprocess.run(adb + ["shell", "dumpsys activity activities | grep -m1 topResumedActivity"],
                         capture_output=True, text=True).stdout
    return "launcher" in out.lower()


def start_mirror(helper, body, out, label):
    t0 = time.time()
    helper.send(MIRROR_START, body)
    sock, connect = helper.accept()
    result = helper.expect(RESULT, 30)
    print("%s: %s (%.2fs), connection channel=%d ref_id=%s" % (
        label, show_result(result), time.time() - t0, one(connect, 2), text(connect, 3)))
    if not one(result, 2):
        sock.close()
        return None, None
    return sock, MirrorReader(sock, out, t0)


def run_trials(args, adb, sock, reader):
    """Typing reliability on the app display, judged on the decoded frames.

    Each trial clears the calculator (tap on C), enters --trial-expr through the chosen
    path and compares the result area of the last frame with the first trial's, which is
    saved as PNG for a look. A trial where nothing (or only part) arrived differs.
    """
    fw, fh = reader.size
    cx, cy = (float(v) for v in args.clear_tap.split(","))
    rows = (int(fh * 0.12), int(fh * 0.34))
    reference, empty = None, None
    results = {}
    for mode in args.trial_modes.split(","):
        good = 0
        for i in range(args.trials):
            sock.sendall(input_touch(1, cx, cy, fw, fh, 1.0))
            time.sleep(0.05)
            sock.sendall(input_touch(2, cx, cy, fw, fh, 0))
            time.sleep(0.35)
            cleared = last_frame_gray(reader.tail())
            if empty is None:
                empty = cleared
            if mode == "keys":
                sock.sendall(input_keys(args.trial_expr))
            elif mode == "text":
                sock.sendall(input_text(args.trial_expr))
            elif mode == "paste":
                sock.sendall(input_paste(args.trial_expr))
            time.sleep(args.trial_wait)
            frame = last_frame_gray(reader.tail())
            if reference is None:
                reference = frame
                if args.snapshot:
                    snapshot(reader.tail(), args.snapshot.replace(".png", "-reference.png"))
                print("  reference differs from the cleared screen by %.2f%% of the result area" % (
                    100 * region_differs(reference, empty, fw, rows)))
            # Sound only if the screen really was cleared before: otherwise a stream that
            # stopped updating would pass every trial.
            was_cleared = region_differs(cleared, reference, fw, rows) >= 0.002
            if was_cleared and region_differs(frame, reference, fw, rows) < 0.002:
                good += 1
            else:
                print("    trial %s #%d: cleared=%s, tasks: %s" % (mode, i, was_cleared, app_tasks(adb, args.app)))
                if args.snapshot:
                    snapshot(reader.tail(), args.snapshot.replace(".png", "-%s-miss%d.png" % (mode, i)))
        results[mode] = good
        print("  trials %-5s: %d/%d showed the reference result for %r" % (mode, good, args.trials, args.trial_expr))
    return results


def run_app(args, adb, helper, abilities):
    if "display.new" not in abilities:
        print("display.new not offered; nothing to test")
        return
    w, h = (int(v) for v in args.app_size.split("x"))
    body = (f_bytes(1, "ra") + f_bytes(2, "app1")
            + f_bytes(3, f_varint(1, w) + f_varint(2, h) + f_varint(3, args.app_dpi), always=True)
            + f_varint(5, args.bitrate) + f_varint(7, args.max_size) + f_bytes(11, args.app))
    main_sock = main_reader = None
    if args.with_main and "mirror.main" in abilities:
        # Whole-screen mirror next to the app mirror. Its stream is the phone's own screen:
        # counted, never saved.
        main_body = f_bytes(1, "rm") + f_bytes(2, "main1") + f_varint(7, 800)
        main_sock, main_reader = start_mirror(helper, main_body, os.devnull, "MirrorStart{main display}")
        helper.send(MIRROR_START, f_bytes(1, "rm2") + f_bytes(2, "main2"))
        print("second main-display MirrorStart: %s" % show_result(helper.expect(RESULT)))
    sock, reader = start_mirror(helper, body, args.out, "MirrorStart{new_display %dx%d, %s}" % (w, h, args.app))
    if not sock:
        return
    if args.second_app:
        body2 = (f_bytes(1, "rb") + f_bytes(2, "app2")
                 + f_bytes(3, f_varint(1, 600) + f_varint(2, 800), always=True) + f_bytes(11, args.second_app))
        sock2, reader2 = start_mirror(helper, body2, os.path.splitext(args.out)[0] + "-second.h264",
                                      "MirrorStart{new_display 600x800, %s}" % args.second_app)
    try:
        reader.wait_packets(3, 6)
        time.sleep(args.settle)
        fw, fh = reader.size
        display = reader.display_id
        print("  display id %d, frame %dx%d, packets so far %d" % (display, fw, fh, reader.packets))
        print("  tasks of %s: %s" % (args.app, app_tasks(adb, args.app)))
        if args.trials:
            run_trials(args, adb, sock, reader)
        if args.tap_first:
            for tap in args.tap:
                x, y = (float(v) for v in tap.split(","))
                sock.sendall(input_touch(1, x, y, fw, fh, 1.0))
                time.sleep(0.06)
                sock.sendall(input_touch(2, x, y, fw, fh, 0))
                print("  tapped %s" % tap)
                time.sleep(1.5)
            args.tap = []
        if args.type:
            sock.sendall(input_keys(args.type))
            print("  typed %r as key events" % args.type)
            time.sleep(1.0)
        if args.text:
            sock.sendall(input_text(args.text))
            print("  sent InputText %r" % args.text)
            time.sleep(1.0)
        if args.paste:
            sock.sendall(input_paste(args.paste))
            print("  sent InputPaste %r" % args.paste)
            time.sleep(1.2)
        for tap in args.tap:
            x, y = (float(v) for v in tap.split(","))
            sock.sendall(input_touch(1, x, y, fw, fh, 1.0))
            time.sleep(0.06)
            sock.sendall(input_touch(2, x, y, fw, fh, 0))
            print("  tapped %s" % tap)
            time.sleep(0.6)
        if args.snapshot:
            time.sleep(0.5)
            snapshot(reader.tail(), args.snapshot)
        if args.app_resize:
            rw, rh = (int(v) for v in args.app_resize.split("x"))
            metas = len(reader.metas)
            helper.send(MIRROR_CONFIGURE, f_bytes(1, "app1") + f_bytes(6, f_varint(1, rw) + f_varint(2, rh)))
            time.sleep(2.0)
            print("  resize %dx%d: MirrorMeta count %d -> %d, now %dx%d, config %d, key %d" % (
                rw, rh, metas, len(reader.metas), reader.size[0], reader.size[1], reader.config, reader.key))
            if args.snapshot:
                snapshot(reader.tail(), args.snapshot.replace(".png", "-resized.png"))
        if args.start_on_display:
            helper.send(START_APP, f_bytes(1, "sd") + f_bytes(2, args.start_on_display) + f_varint(3, display))
            print("  StartApp{%s, display %d}: %s" % (args.start_on_display, display, show_result(helper.expect(RESULT, 15))))
            time.sleep(2.0)
            print("  tasks of %s: %s" % (args.start_on_display, app_tasks(adb, args.start_on_display)))
            helper.send(START_APP, f_bytes(1, "sb") + f_bytes(2, "no.such.package.tether") + f_varint(3, display))
            print("  StartApp{unknown package}: %s" % show_result(helper.expect(RESULT, 15)))
            helper.send(START_APP, f_bytes(1, "sc") + f_bytes(2, args.start_on_display) + f_varint(3, 9999))
            print("  StartApp{display 9999}: %s" % show_result(helper.expect(RESULT, 15)))
            if args.snapshot:
                snapshot(reader.tail(), args.snapshot.replace(".png", "-started.png"))
        if args.ime_state:
            out = subprocess.run(adb + ["shell", "dumpsys input_method | grep -m3 -E 'mInputShown=|mCurTokenDisplayId=|mImeWindowVis='"],
                                 capture_output=True, text=True).stdout
            print("  input method: %s" % " ".join(out.split()))
        if args.start_main:
            # Only when the phone shows its launcher: this puts the app on the phone's own screen.
            if not main_top_is_launcher(adb):
                print("  StartApp on the main display skipped: the phone is showing an app (in use)")
            else:
                helper.send(START_APP, f_bytes(1, "sa") + f_bytes(2, args.app))
                print("  StartApp{%s, display 0}: %s" % (args.app, show_result(helper.expect(RESULT, 15))))
                time.sleep(1.5)
                print("  tasks of %s: %s" % (args.app, app_tasks(adb, args.app)))

        if args.hold:
            time.sleep(args.hold)
        if main_reader:
            print("  concurrent main mirror: %s, %d packets" % (main_reader.metas[-1] if main_reader.metas else "no meta",
                                                               main_reader.packets))
            helper.send(MIRROR_STOP, f_bytes(1, "main1"))
            ended = helper.expect(MIRROR_ENDED)
            print("  MirrorEnded mirror_id=%s reason=%s" % (text(ended, 1), text(ended, 2)))
            main_sock.close()
        if args.second_app and sock2:
            time.sleep(1.5)
            print("  second app mirror: display %d, %d packets; first app still at %d packets" % (
                reader2.display_id, reader2.packets, reader.packets))
            if args.snapshot:
                snapshot(reader2.tail(), args.snapshot.replace(".png", "-second.png"))
            # closing the connection from the desktop side must end that mirror only
            sock2.close()
            ended = helper.expect(MIRROR_ENDED)
            print("  closed its socket: MirrorEnded mirror_id=%s reason=%s" % (text(ended, 1), text(ended, 2)))
        if args.close_with_back:
            t = time.time()
            for _ in range(args.close_with_back):
                sock.sendall(input_keys("<"))
                time.sleep(0.4)
            try:
                ended = helper.expect(MIRROR_ENDED, 10)
                print("  after BACK: MirrorEnded mirror_id=%s reason=%s (%.1fs)" % (
                    text(ended, 1), text(ended, 2), time.time() - t))
            except TimeoutError:
                print("  after BACK: no MirrorEnded within 10 s; stopping")
                helper.send(MIRROR_STOP, f_bytes(1, "app1"))
                ended = helper.expect(MIRROR_ENDED)
                print("  MirrorEnded mirror_id=%s reason=%s" % (text(ended, 1), text(ended, 2)))
        else:
            helper.send(MIRROR_STOP, f_bytes(1, "app1"))
            ended = helper.expect(MIRROR_ENDED)
            print("  MirrorEnded mirror_id=%s reason=%s" % (text(ended, 1), text(ended, 2)))
        reader.done.wait(5)
        reader.summary()
        time.sleep(1.0)
        left = subprocess.run(adb + ["shell", "dumpsys display | grep -c 'tether:app1' ; "
                                     "dumpsys activity activities | grep -c '%s'" % args.app],
                              capture_output=True, text=True).stdout.split()
        print("  after end: display entries %s, activity entries of the app %s" % tuple(left[:2]))
    finally:
        sock.close()


def audio_policies(adb):
    """Dynamic audio policies currently registered (the lines between the header and the event log)."""
    out = subprocess.run(adb + ["shell", "dumpsys audio"], capture_output=True, text=True).stdout
    if "Audio policies:" not in out:
        return -1
    section = out.split("Audio policies:", 1)[1].split("Events log:", 1)[0]
    return sum(1 for line in section.splitlines() if line.strip())


def submix_inputs(adb):
    """Active capture clients on the remote submix (what OUTPUT uses)."""
    out = subprocess.run(adb + ["shell", "dumpsys media.audio_policy"], capture_output=True, text=True).stdout
    return sum(1 for line in out.splitlines() if "AUDIO_SOURCE_REMOTE_SUBMIX" in line and "active" in line.lower())


def run_audio(args, adb, helper, abilities):
    names = {1: "output", 2: "playback", 3: "playback_dup"}
    wanted = [args.audio_source] if args.audio_source else [n for n in names if "audio." + names[n] in abilities]
    if not wanted:
        print("no audio ability offered")
    for source in wanted:
        audio_id = "au%d" % source
        t0 = time.time()
        helper.send(AUDIO_START, f_bytes(1, "r" + audio_id) + f_bytes(2, audio_id) + f_varint(3, source)
                    + f_varint(4, args.bitrate))
        sock, connect = helper.accept()
        result = helper.expect(RESULT, 20)
        print("AudioStart{%s}: %s (%.2fs), connection channel=%d ref_id=%s" % (
            names.get(source, source), show_result(result), time.time() - t0, one(connect, 2), text(connect, 3)))
        if not one(result, 2):
            sock.close()
            continue
        if source == wanted[0]:
            helper.send(AUDIO_START, f_bytes(1, "rbusy") + f_bytes(2, "busy") + f_varint(3, source))
            print("  second AudioStart: %s" % show_result(helper.expect(RESULT)))
        packets, head, meta = [], [None], [None]
        pts = []
        done = threading.Event()

        def reader():
            try:
                while True:
                    kind, n = struct.unpack(">BI", read_exact(sock, 5))
                    payload = read_exact(sock, n)
                    if kind == 1:
                        meta[0] = decode(payload)
                    elif kind == 2:
                        if payload[8] & 1:
                            head[0] = payload[9:]
                        else:
                            pts.append(struct.unpack(">Q", payload[:8])[0])
                            packets.append(payload[9:])
            except (EOFError, OSError):
                pass
            done.set()

        threading.Thread(target=reader, daemon=True).start()
        if args.play:
            time.sleep(0.5)
            subprocess.run(adb + ["shell", args.play], capture_output=True)
        time.sleep(args.seconds)
        print("  registered audio policies while capturing: %d" % audio_policies(adb))
        if args.audio_kill:
            # SIGKILL: nothing in the helper can undo the routing; audioserver has to.
            subprocess.run(adb + ["shell", "kill -9 $(ps -A -o PID,ARGS | grep '[o]rg.tether.shell.Main tether_test' "
                                           "| awk '{print $1}')"])
            time.sleep(1.5)
            print("  after kill -9 of the helper: registered audio policies %d, remote submix inputs %d" % (
                audio_policies(adb), submix_inputs(adb)))
            return
        helper.send(AUDIO_STOP, f_bytes(1, audio_id))
        ended = helper.expect(AUDIO_ENDED)
        print("  AudioEnded audio_id=%s reason=%s" % (text(ended, 1), text(ended, 2)))
        done.wait(5)
        sock.close()
        m = meta[0] or {}
        print("  AudioMeta codec=%s rate=%d channels=%d source=%d" % (text(m, 1), one(m, 2), one(m, 3), one(m, 4)))
        if head[0] is None or not packets:
            print("  no OpusHead or no packets (%d)" % len(packets))
            continue
        sizes = sorted(len(p) for p in packets)
        span = (pts[-1] - pts[0]) / 1e6 if len(pts) > 1 else 0
        silent = sum(1 for p in packets if len(p) <= 3)
        path = "%s-%s.opus" % (os.path.splitext(args.out)[0], names.get(source, source))
        write_ogg_opus(path, head[0], packets)
        print("  OpusHead %d bytes (%s...), %d packets over %.2fs, sizes min/med/max %d/%d/%d, %d silent (<=3 bytes) -> %s" % (
            len(head[0]), head[0][:8], len(packets), span, sizes[0], sizes[len(sizes) // 2], sizes[-1], silent, path))
        time.sleep(0.5)


# ---- camera (M4.3) ---------------------------------------------------------------

FACING = {0: "unspecified", 1: "front", 2: "back", 3: "external"}


def packed_varints(values):
    """A repeated uint32 field: packed (bytes) or one varint per entry."""
    out = []
    for v in values:
        if isinstance(v, int):
            out.append(v)
            continue
        i = 0
        while i < len(v):
            n = shift = 0
            while True:
                b = v[i]
                i += 1
                n |= (b & 0x7F) << shift
                shift += 7
                if not b & 0x80:
                    break
            out.append(n)
    return out


class BitReader:
    def __init__(self, data):
        self.data, self.pos = data, 0

    def bit(self):
        b = (self.data[self.pos >> 3] >> (7 - (self.pos & 7))) & 1
        self.pos += 1
        return b

    def bits(self, n):
        v = 0
        for _ in range(n):
            v = v << 1 | self.bit()
        return v

    def ue(self):
        zeros = 0
        while self.bit() == 0:
            zeros += 1
        return (1 << zeros) - 1 + self.bits(zeros)

    def se(self):
        v = self.ue()
        return (v + 1) // 2 if v & 1 else -(v // 2)


def sps_info(annexb):
    """(width, height, profile_idc, level_idc) from the first SPS in Annex-B data, or None."""
    i = 0
    while True:
        i = annexb.find(b"\x00\x00\x01", i)
        if i < 0 or i + 4 > len(annexb):
            return None
        i += 3
        if annexb[i] & 0x1F == 7:
            break
    end = annexb.find(b"\x00\x00\x01", i)
    nal = annexb[i + 1:end if end > 0 else len(annexb)]
    rbsp = bytearray()
    zeros = 0
    for b in nal:  # drop emulation prevention bytes
        if zeros >= 2 and b == 3:
            zeros = 0
            continue
        rbsp.append(b)
        zeros = zeros + 1 if b == 0 else 0
    r = BitReader(bytes(rbsp) + b"\x00" * 8)
    profile = r.bits(8)
    r.bits(8)
    level = r.bits(8)
    r.ue()
    chroma = 1
    if profile in (100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135):
        chroma = r.ue()
        if chroma == 3:
            r.bit()
        r.ue()
        r.ue()
        r.bit()
        if r.bit():
            for k in range(8 if chroma != 3 else 12):
                if r.bit():
                    last = nxt = 8
                    for _ in range(16 if k < 6 else 64):
                        if nxt:
                            nxt = (last + r.se()) % 256
                        last = nxt or last
    r.ue()
    poc = r.ue()
    if poc == 0:
        r.ue()
    elif poc == 1:
        r.bit()
        r.se()
        r.se()
        for _ in range(r.ue()):
            r.se()
    r.ue()
    r.bit()
    w_mbs = r.ue() + 1
    h_units = r.ue() + 1
    frame_mbs_only = r.bit()
    if not frame_mbs_only:
        r.bit()
    r.bit()
    left = right = top = bottom = 0
    if r.bit():
        left, right, top, bottom = r.ue(), r.ue(), r.ue(), r.ue()
    sub_w = 1 if chroma in (0, 3) else 2
    sub_h = 2 if chroma == 1 else 1
    crop_x = sub_w
    crop_y = sub_h * (2 - frame_mbs_only)
    if chroma == 0:
        crop_x, crop_y = 1, 2 - frame_mbs_only
    width = w_mbs * 16 - crop_x * (left + right)
    height = (2 - frame_mbs_only) * h_units * 16 - crop_y * (top + bottom)
    return width, height, profile, level


class CameraReader:
    """Reads a CAMERA connection in a thread. Keeps counters only; every payload is dropped."""

    def __init__(self, sock, t0):
        self.sock, self.t0 = sock, t0
        self.meta = None
        self.meta_first = True
        self.packets = self.bytes = self.config = self.key = self.other_kinds = 0
        self.first_packet = self.first_key = self.first_frame = None
        self.first_flags = []
        self.sps = None
        self.pts = []          # of access units, microseconds
        self.config_pts = []
        self.key_times = []
        self.sizes = []
        self.done = threading.Event()
        threading.Thread(target=self._run, daemon=True).start()

    def _run(self):
        try:
            while True:
                kind, n = struct.unpack(">BI", read_exact(self.sock, 5))
                payload = read_exact(self.sock, n)
                now = time.time() - self.t0
                if kind == 1:
                    self.meta_first = self.packets == 0 and self.meta is None
                    self.meta = decode(payload)
                elif kind == 2:
                    pts, flags = struct.unpack(">QB", payload[:9])
                    if len(self.first_flags) < 4:
                        self.first_flags.append(flags)
                    if self.first_packet is None:
                        self.first_packet = now
                    self.packets += 1
                    self.bytes += n - 9
                    if flags & 1:
                        self.config += 1
                        self.config_pts.append(pts)
                        if self.sps is None:
                            self.sps = sps_info(payload[9:])
                    else:
                        if self.first_frame is None:
                            self.first_frame = now
                        self.pts.append(pts)
                        self.sizes.append(n - 9)
                    if flags & 2:
                        self.key += 1
                        self.key_times.append(now)
                        if self.first_key is None:
                            self.first_key = now
                else:
                    self.other_kinds += 1
                del payload
        except (EOFError, OSError):
            pass
        self.done.set()

    def summary(self):
        m = self.meta or {}
        print("  CameraMeta%s codec=%d %dx%d fps=%d device_camera=%s facing=%s sensor_orientation=%d" % (
            "" if self.meta_first else " (NOT first)", one(m, 1), one(m, 2), one(m, 3), one(m, 4), text(m, 5),
            FACING.get(one(m, 6), one(m, 6)), one(m, 7)))
        fmt = lambda v: "%.2fs" % v if v is not None else "never"
        print("  %d packets, %d bytes, %d config, %d key frames; first packet %s, first frame %s, first key frame %s; "
              "flags of the first packets %s" % (self.packets, self.bytes, self.config, self.key, fmt(self.first_packet),
                                                 fmt(self.first_frame), fmt(self.first_key), self.first_flags))
        if self.sps:
            ok = self.sps[:2] == (one(m, 2), one(m, 3))
            print("  SPS: %dx%d profile %d level %d -> %s CameraMeta" % (self.sps + ("matches" if ok else "DIFFERS FROM",)))
        else:
            print("  SPS: none parsed")
        print("  config PTS %s (expected 0)" % sorted(set(self.config_pts)))
        if len(self.pts) > 1:
            deltas = [b - a for a, b in zip(self.pts, self.pts[1:])]
            span = (self.pts[-1] - self.pts[0]) / 1e6
            sd = sorted(deltas)
            print("  %d frames over %.2fs = %.1f fps; PTS monotonic: %s; frame gap min/med/max %.1f/%.1f/%.1f ms; "
                  "frame bytes min/med/max %d/%d/%d; %.0f kbit/s" % (
                      len(self.pts), span, (len(self.pts) - 1) / span if span else 0, all(d > 0 for d in deltas),
                      sd[0] / 1e3, sd[len(sd) // 2] / 1e3, sd[-1] / 1e3,
                      min(self.sizes), sorted(self.sizes)[len(self.sizes) // 2], max(self.sizes),
                      sum(self.sizes) * 8 / span / 1e3 if span else 0))
        if self.other_kinds:
            print("  UNEXPECTED record kinds: %d" % self.other_kinds)


def open_cameras(adb):
    """cameraserver's active clients right now: camera id and client package only."""
    out = subprocess.run(adb + ["shell", "dumpsys media.camera | grep -E '^\\(Camera ID: ' || true"],
                         capture_output=True, text=True).stdout
    clients = []
    for line in out.splitlines():
        cam = line.split("Camera ID: ", 1)[1].split(",", 1)[0]
        pkg = line.split("Client Package Name: ", 1)[1].split(",", 1)[0] if "Client Package Name: " in line else "?"
        clients.append("%s (%s)" % (cam, pkg))
    return ", ".join(clients) if clients else "none"


def camera_list(helper, request_id="cl"):
    helper.send(CAMERA_LIST_REQUEST, f_bytes(1, request_id))
    msg = helper.expect(CAMERA_LIST, 15)
    cameras = []
    for raw in msg.get(2, []):
        c = decode(raw)
        sizes = [(one(s, 1), one(s, 2)) for s in (decode(x) for x in c.get(4, []))]
        cameras.append({"id": text(c, 1), "facing": one(c, 2), "orientation": one(c, 3), "sizes": sizes,
                        "fps": packed_varints(c.get(5, [])), "torch": bool(one(c, 6)), "max_zoom": one(c, 7, 0.0)})
    return cameras


def camera_start_body(args, camera_id, request_id, facing=None, device=None):
    w, h = (int(v) for v in args.camera_size.split("x")) if args.camera_size else (0, 0)
    facing = facing if facing is not None else {"": 0, "front": 1, "back": 2}[args.camera_facing]
    device = device if device is not None else args.camera_device
    return (f_bytes(1, request_id) + f_bytes(2, camera_id) + f_bytes(3, device) + f_varint(4, facing)
            + f_varint(5, w) + f_varint(6, h) + f_varint(7, args.camera_fps) + f_varint(9, args.bitrate))


def camera_start(helper, body, label):
    """-> (socket, reader) or (None, None). The helper dials CAMERA before it answers."""
    t0 = time.time()
    helper.send(CAMERA_START, body)
    helper.listener.settimeout(3)
    try:
        sock, connect = helper.accept()
    except (socket.timeout, TimeoutError):
        sock = None
    finally:
        helper.listener.settimeout(20)
    result = helper.expect(RESULT, 15)
    if sock is None:
        print("%s: %s (%.2fs), no connection" % (label, show_result(result), time.time() - t0))
        return None, None
    print("%s: %s (%.2fs), connection channel=%d ref_id=%s" % (
        label, show_result(result), time.time() - t0, one(connect, 2), text(connect, 3)))
    if not one(result, 2):
        sock.close()
        return None, None
    return sock, CameraReader(sock, t0)


def run_camera(args, adb, helper, abilities):
    if "camera" not in abilities:
        print("camera not offered; nothing to test")
        return
    print("cameras open before: %s" % open_cameras(adb))
    t = time.time()
    cameras = camera_list(helper)
    print("CameraList (%.2fs): %d cameras" % (time.time() - t, len(cameras)))
    for c in cameras:
        print("  id=%s facing=%s sensor_orientation=%d torch=%s max_zoom=%.1f fps=%s" % (
            c["id"], FACING.get(c["facing"], c["facing"]), c["orientation"], c["torch"], c["max_zoom"], c["fps"]))
        print("    %d sizes: %s" % (len(c["sizes"]), " ".join("%dx%d" % s for s in c["sizes"])))
    if args.camera_list_only:
        return

    helper.send(CAMERA_START, f_bytes(1, "rbad") + f_bytes(2, "bad") + f_bytes(3, "no-such-camera"))
    print("CameraStart{unknown device_camera}: %s" % show_result(helper.expect(RESULT)))

    sock, reader = camera_start(helper, camera_start_body(args, "cam1", "rc1"),
                                "CameraStart{device=%r facing=%s size=%s fps=%d}" % (
                                    args.camera_device, args.camera_facing or "unspecified", args.camera_size or "0",
                                    args.camera_fps))
    if not sock:
        print("cameras open after the failed start: %s" % open_cameras(adb))
        return
    try:
        helper.send(CAMERA_START, f_bytes(1, "rbusy") + f_bytes(2, "cam-busy"))
        print("  second CameraStart: %s" % show_result(helper.expect(RESULT)))
        time.sleep(1.0)
        print("  cameras open while capturing: %s; %s" % (open_cameras(adb), panel_state(adb)))
        m = reader.meta or {}
        used = next((c for c in cameras if c["id"] == text(m, 5)), None)

        if args.camera_kill:
            subprocess.run(adb + ["shell", "kill -9 $(ps -A -o PID,ARGS | grep '[o]rg.tether.shell.Main tether_test' "
                                           "| awk '{print $1}')"])
            time.sleep(1.5)
            print("  after kill -9 of the helper: cameras open %s, connection closed %s, %d packets" % (
                open_cameras(adb), reader.done.is_set(), reader.packets))
            return

        if args.camera_preempt:
            other = Helper(adb, "tether_test2", verbose=args.verbose_second, classpath=args.classpath, extra="only=camera")
            other.start()
            try:
                t = time.time()
                sock2, reader2 = camera_start(other, camera_start_body(args, "cam2", "rc2", device=text(m, 5)),
                                              "  second helper CameraStart{same camera}")
                try:
                    ended = helper.expect(CAMERA_ENDED, 8)
                    print("  first helper: CameraEnded camera_id=%s reason=%s (%.2fs after the second start)" % (
                        text(ended, 1), text(ended, 2), time.time() - t))
                except TimeoutError:
                    print("  first helper: no CameraEnded within 8 s (not pre-empted); packets %d" % reader.packets)
                    helper.send(CAMERA_STOP, f_bytes(1, "cam1"))
                    ended = helper.expect(CAMERA_ENDED, 5)
                    print("  first helper: CameraEnded reason=%s" % text(ended, 2))
                if sock2:
                    time.sleep(1.0)
                    other.send(CAMERA_STOP, f_bytes(1, "cam2"))
                    ended = other.expect(CAMERA_ENDED, 5)
                    reader2.done.wait(5)
                    print("  second helper: CameraEnded reason=%s, %d packets, %d key frames" % (
                        text(ended, 2), reader2.packets, reader2.key))
                    sock2.close()
            finally:
                print("  second helper exit: %s" % other.stop())
            reader.done.wait(5)
            reader.summary()
            time.sleep(0.5)
            print("cameras open after: %s" % open_cameras(adb))
            return

        before = reader.key
        t = time.time()
        helper.send(CAMERA_CONFIGURE, f_bytes(1, "cam1") + f_varint(6, 1))
        while reader.key == before and time.time() - t < 2:
            time.sleep(0.005)
        print("  request_keyframe: key frames %d -> %d after %.0f ms" % (before, reader.key, (time.time() - t) * 1e3))

        if args.camera_torch:
            if used and not used["torch"]:
                print("  torch: camera %s has no flash; sending it anyway (must be ignored)" % used["id"])
            p = reader.packets
            helper.send(CAMERA_CONFIGURE, f_bytes(1, "cam1") + f_varint(3, 1) + f_varint(4, 1))
            time.sleep(1.0)
            print("  torch on for 1 s: packets +%d, cameras open %s" % (reader.packets - p, open_cameras(adb)))
            helper.send(CAMERA_CONFIGURE, f_bytes(1, "cam1") + f_varint(3, 1))
            time.sleep(0.5)
            print("  torch off: stream alive %s" % (not reader.done.is_set()))
        if args.camera_zoom:
            p = reader.packets
            helper.send(CAMERA_CONFIGURE, f_bytes(1, "cam1") + f_float(5, args.camera_zoom))
            time.sleep(1.0)
            helper.send(CAMERA_CONFIGURE, f_bytes(1, "cam1") + f_float(5, 1.0))
            time.sleep(0.5)
            print("  zoom %.1f then 1.0: packets +%d, stream alive %s" % (
                args.camera_zoom, reader.packets - p, not reader.done.is_set()))
        if args.camera_bitrate2:
            n0, b0, t0 = len(reader.sizes), sum(reader.sizes), time.time()
            time.sleep(1.0)
            n1, b1, t1 = len(reader.sizes), sum(reader.sizes), time.time()
            helper.send(CAMERA_CONFIGURE, f_bytes(1, "cam1") + f_varint(2, args.camera_bitrate2))
            time.sleep(1.0)
            n2, b2, t2 = len(reader.sizes), sum(reader.sizes), time.time()
            time.sleep(1.0)
            n3, b3, t3 = len(reader.sizes), sum(reader.sizes), time.time()
            print("  bitrate -> %d: %.0f kbit/s before, %.0f kbit/s in the second after the change settled" % (
                args.camera_bitrate2, (b1 - b0) * 8 / (t1 - t0) / 1e3, (b3 - b2) * 8 / (t3 - t2) / 1e3))

        remaining = args.seconds - (time.time() - reader.t0)
        if remaining > 0:
            time.sleep(remaining)

        if args.camera_close_socket:
            t = time.time()
            sock.close()
            ended = helper.expect(CAMERA_ENDED, 5)
            print("closed the CAMERA connection: CameraEnded camera_id=%s reason=%s (%.0f ms)" % (
                text(ended, 1), text(ended, 2), (time.time() - t) * 1e3))
        elif args.camera_restart:
            other_facing = 1 if one(m, 6) == 2 else 2
            t = time.time()
            helper.send(CAMERA_STOP, f_bytes(1, "cam1"))
            sock3, reader3 = camera_start(helper, camera_start_body(args, "cam3", "rc3", facing=other_facing, device=""),
                                          "CameraStop + CameraStart{facing=%s} back to back" % FACING[other_facing])
            ended = helper.expect(CAMERA_ENDED, 5)
            print("  CameraEnded camera_id=%s reason=%s" % (text(ended, 1), text(ended, 2)))
            if sock3:
                time.sleep(2.0)
                helper.send(CAMERA_STOP, f_bytes(1, "cam3"))
                ended = helper.expect(CAMERA_ENDED, 5)
                print("  CameraEnded camera_id=%s reason=%s (%.2fs for stop, switch and 2 s of capture)" % (
                    text(ended, 1), text(ended, 2), time.time() - t))
                reader3.done.wait(5)
                reader3.summary()
                sock3.close()
        else:
            t = time.time()
            helper.send(CAMERA_STOP, f_bytes(1, "cam1"))
            ended = helper.expect(CAMERA_ENDED, 5)
            print("CameraStop: CameraEnded camera_id=%s reason=%s (%.0f ms)" % (
                text(ended, 1), text(ended, 2), (time.time() - t) * 1e3))
        reader.done.wait(5)
        print("  CAMERA connection closed by the helper: %s" % reader.done.is_set())
        reader.summary()
        print("cameras open right after CameraEnded: %s" % open_cameras(adb))
    finally:
        try:
            sock.close()
        except OSError:
            pass


# ---- helper process -------------------------------------------------------------


class Helper:
    """One helper instance: reverse tunnel, adb shell process, control connection."""

    def __init__(self, adb, name, verbose=True, classpath=CLASSPATH, extra=""):
        self.command = "CLASSPATH=%s exec app_process / org.tether.shell.Main %s %s" % (classpath, name, extra)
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
        self.kept = []  # CameraEnded messages passed over while waiting for something else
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
        for i, (got, msg) in enumerate(self.kept):
            if got == field:
                del self.kept[i]
                return msg
        while True:
            try:
                got, msg = self.inbox.get(timeout=max(0.01, deadline - time.time()))
            except queue.Empty:
                raise TimeoutError("no %s within %ss" % (NAMES.get(field, field), timeout))
            if got == field:
                return msg
            if got == 0:
                raise EOFError("control connection closed while waiting for %s" % NAMES.get(field, field))
            if got == CAMERA_ENDED:
                self.kept.append((got, msg))  # may arrive before the result of the next start
                continue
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
    # Only our own instances; a running daemon has its helper too and that one is not ours.
    out = subprocess.run(adb + ["shell", "ps -A -o PID,ARGS | grep '[o]rg.tether.shell' | grep -E 'tether_test|CleanUp' || true"],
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
    ap.add_argument("--app", default="", help="package to stream on a new virtual display")
    ap.add_argument("--app-size", default="720x1280")
    ap.add_argument("--app-dpi", type=int, default=0)
    ap.add_argument("--app-resize", default="")
    ap.add_argument("--settle", type=float, default=2.0, help="seconds to let the app draw")
    ap.add_argument("--type", default="", help="characters sent as key events (digits, + - * / = . and < for BACK)")
    ap.add_argument("--text", default="", help="InputText")
    ap.add_argument("--paste", default="", help="InputPaste")
    ap.add_argument("--tap", action="append", default=[], help="X,Y in frame pixels (repeatable)")
    ap.add_argument("--trials", type=int, default=0, help="typing reliability trials per mode (calculator)")
    ap.add_argument("--trial-modes", default="keys,text,paste")
    ap.add_argument("--trial-expr", default="12+34")
    ap.add_argument("--trial-wait", type=float, default=0.7)
    ap.add_argument("--clear-tap", default="120,645", help="frame position of the calculator's C key")
    ap.add_argument("--tap-first", action="store_true", help="do the --tap list before typing instead of after")
    ap.add_argument("--snapshot", default="")
    ap.add_argument("--start-main", action="store_true")
    ap.add_argument("--start-on-display", default="", help="StartApp of this package on the app display")
    ap.add_argument("--ime-state", action="store_true", help="print whether a soft keyboard is shown, and where")
    ap.add_argument("--hold", type=float, default=0)
    ap.add_argument("--close-with-back", type=int, default=0, help="send BACK this many times, expect app_closed")
    ap.add_argument("--with-main", action="store_true", help="also run a main-display mirror (stream not saved)")
    ap.add_argument("--second-app", default="", help="a second app mirror at the same time")
    ap.add_argument("--audio", action="store_true")
    ap.add_argument("--audio-source", type=int, default=0)
    ap.add_argument("--audio-kill", action="store_true", help="kill -9 the helper while capturing, check the routing")
    ap.add_argument("--play", default="", help="shell command run on the phone once capture runs")
    ap.add_argument("--camera", action="store_true", help="camera capture; counts packets, saves nothing")
    ap.add_argument("--camera-list-only", action="store_true")
    ap.add_argument("--camera-device", default="", help="CameraInfo.id")
    ap.add_argument("--camera-facing", default="", choices=["", "front", "back"])
    ap.add_argument("--camera-size", default="", help="WxH, default 1280x720")
    ap.add_argument("--camera-fps", type=int, default=0)
    ap.add_argument("--camera-torch", action="store_true", help="torch on for a second")
    ap.add_argument("--camera-zoom", type=float, default=0)
    ap.add_argument("--camera-bitrate2", type=int, default=0, help="CameraConfigure{bitrate} mid-stream")
    ap.add_argument("--camera-close-socket", action="store_true")
    ap.add_argument("--camera-preempt", action="store_true")
    ap.add_argument("--camera-kill", action="store_true")
    ap.add_argument("--camera-restart", action="store_true")
    ap.add_argument("--verbose-second", action="store_true", help="show the second helper's stderr")
    args = ap.parse_args()
    adb = ["adb"] + (["-s", args.serial] if args.serial else [])

    # The camera run probes nothing else: no display, clipboard or audio is touched.
    helper = Helper(adb, "tether_test", classpath=args.classpath, extra="only=camera" if args.camera else "")
    second = None
    try:
        hello = helper.start()
        print("ShellHello after %.2fs:" % helper.startup)
        print("  protocol=%d helper_version=%d sdk=%d release=%s %s %s" % (
            one(hello, 1), one(hello, 2), one(hello, 3), text(hello, 4), text(hello, 5), text(hello, 6)))
        abilities = [a.decode() for a in hello.get(7, [])]
        print("  abilities=%s" % abilities)
        print("  display %dx%d rotation=%d dpi=%d" % (one(hello, 8), one(hello, 9), one(hello, 10), one(hello, 11)))
        if args.app:
            run_app(args, adb, helper, abilities)
            return
        if args.audio:
            run_audio(args, adb, helper, abilities)
            return
        if args.camera:
            run_camera(args, adb, helper, abilities)
            return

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
        print("test helper processes left on the phone: %s" % helper_processes(adb))


if __name__ == "__main__":
    sys.exit(main())
