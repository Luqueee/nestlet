#!/usr/bin/env python3
"""End-of-build boot check for a macOS bundle (Python 3 stdlib only).

Cold-boots the bundle components with the machine definition of
crates/nestlet-vmm/src/qemu/macos.rs (on a throwaway qcow2 overlay of the disk and a copy of the
firmware vars; the inputs are never written) and checks that

  1. the OpenCore picker is showing and lists a "macOS" entry, and
  2. after selecting it, the guest agent answers over the serial link with the first DATA
     frame `NESTLET_READY_V1\\n` (framing of crates/nestlet-protocol/src/link.rs).

Exit status: 0 both checks passed, 1 a check failed, 2 usage or environment error.

Picker detection has no OCR: the screen is dumped over QMP and the "macOS" label is matched
against a built-in 1-bit bitmap of the picker font (OpenCore default theme, 1280x800 guest
screen). A picker that renders differently is NOT recognised; the check then fails closed.
"""
import argparse
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import zlib

MAC = "52:54:00:c9:18:27"  # fixed by the backend so restored guests see the same NIC
CPU_MODEL = ("Skylake-Client,-hle,-rtm,kvm=on,vendor=GenuineIntel,vmware-cpuid-freq=on,"
             "+ssse3,+sse4.2,+popcnt,+avx,+aes,+xsave,+xsaveopt,check")
READY = b"NESTLET_READY_V1\n"
DATA, ACK, RESET = 0, 1, 2

# "macOS" label of the OpenCore picker (grey > 110 = '#'), 34x8, label top-left at (700, 466)
# when the entry is the 2nd one of a two-entry picker; matched at any position.
LABEL = [
    ".....................###.....##...",
    "....................######..#####.",
    ".######..###...###.##....#..#...#.",
    "########.#.##..#.####....##.####..",
    "##.##..#.####.##...##....##..####.",
    "##.##..######.##...##....#.##...#.",
    "##.##..###.##.##.##.##..##..#...#.",
    "##.##..#.#####.###...####...#####.",
]
ON = [(x, y) for y, r in enumerate(LABEL) for x, c in enumerate(r) if c == "#"]
OFF = [(x, y) for y, r in enumerate(LABEL) for x, c in enumerate(r) if c == "."]


class CheckError(Exception):
    pass


class EnvError(Exception):
    pass


def smp(cpus):
    if cpus > 1 and cpus % 2 == 0:
        return f"{cpus},cores={cpus // 2},threads=2,sockets=1"
    return f"{cpus},cores={cpus},threads=1,sockets=1"


def esc(path):
    return str(path).replace(",", ",,")


def build_argv(a, disk, fmt, vars_, control, qmp):
    return [
        a.qemu, "-enable-kvm", "-m", str(a.memory_mib), "-cpu", a.cpu_model, "-machine", a.machine,
        "-device", "qemu-xhci,id=xhci",
        "-device", "usb-kbd,bus=xhci.0", "-device", "usb-tablet,bus=xhci.0",
        "-smp", smp(a.cpus),
        "-device", "isa-applesmc,osk=" + a.smc_osk.replace(",", ",,"),
        "-drive", f"if=pflash,format=raw,readonly=on,file={esc(a.code)}",
        "-drive", f"if=pflash,format=raw,file={esc(vars_)}",
        "-smbios", "type=2", "-device", "ich9-ahci,id=sata",
        "-drive", f"id=OpenCoreBoot,if=none,snapshot=on,format=raw,file={esc(a.loader)}",
        "-device", "ide-hd,bus=sata.2,drive=OpenCoreBoot",
        "-drive", f"id=MacHDD,if=none,file={esc(disk)},format={fmt},discard=unmap,detect-zeroes=unmap",
        "-device", "ide-hd,bus=sata.4,drive=MacHDD",
        "-netdev", "user,id=net0,restrict=on",
        "-device", f"virtio-net-pci,netdev=net0,id=net0,mac={MAC}",
        "-device", "vmware-svga", "-display", "none", "-no-reboot",
        "-chardev", f"socket,id=control,path={esc(control)}",
        "-device", "isa-serial,chardev=control",
        "-qmp", f"unix:{esc(qmp)},server=on,wait=off",
    ]


def printable(argv):
    return " ".join("isa-applesmc,osk=<redacted>" if x.startswith("isa-applesmc,osk=") else x
                    for x in argv)


# ---- QMP -------------------------------------------------------------------------------------
class Qmp:
    def __init__(self, path, proc, deadline):
        while True:
            if proc.poll() is not None:
                raise EnvError(f"QEMU exited early ({proc.returncode})")
            try:
                self.s = socket.socket(socket.AF_UNIX)
                self.s.connect(path)
                break
            except OSError:
                self.s.close()
                if time.time() > deadline:
                    raise EnvError("QMP socket did not appear")
                time.sleep(0.1)
        self.f = self.s.makefile("rw")
        self.f.readline()
        self.call("qmp_capabilities")

    def call(self, cmd, **args):
        self.f.write(json.dumps({"execute": cmd, "arguments": args}) + "\n")
        self.f.flush()
        while True:
            line = self.f.readline()
            if not line:
                raise EnvError("QMP closed")
            r = json.loads(line)
            if "return" in r:
                return r["return"]
            if "error" in r:
                raise EnvError(f"QMP {cmd}: {r['error']}")

    def key(self, name):
        self.call("send-key", keys=[{"type": "qcode", "data": name}])


# ---- picker ----------------------------------------------------------------------------------
def read_ppm(path):
    d = open(path, "rb").read()
    _, wh, _, px = d.split(b"\n", 3)
    w, h = map(int, wh.split())
    return w, h, px


def grey(w, px, x, y):
    i = (y * w + x) * 3
    return (px[i] + px[i + 1] + px[i + 2]) // 3


def analyse(w, h, px):
    """-> (nonblack, macos_label_xy or None, highlight_center_x or None)"""
    nonblack = any(px[i] > 40 for i in range(0, len(px), 97))
    y0, y1 = h // 4, h * 7 // 8
    # bright pixels of the label band (labels sit below the icons, in the middle of the screen)
    bright = set()
    for y in range(y0, y1):
        row = y * w * 3
        for x in range(w):
            i = row + x * 3
            if px[i] > 110 and px[i + 1] > 110 and px[i + 2] > 110:
                bright.add((x, y))
    label = None
    ax, ay = ON[0]
    for (x, y) in sorted(bright, key=lambda p: (p[1], p[0])):
        ox, oy = x - ax, y - ay
        if ox < 0 or oy < 0 or ox + 34 > w or oy + 8 > h:
            continue
        if all((ox + dx, oy + dy) in bright for dx, dy in ON) and \
                sum((ox + dx, oy + dy) not in bright for dx, dy in OFF) >= 0.9 * len(OFF):
            label = (ox, oy)
            break
    highlight = None
    if label:
        # the selected entry is a flat (128,128,128) box above its label
        yy = label[1] - 144
        xs = [x for x in range(w) if all(abs(px[(yy * w + x) * 3 + k] - 128) <= 6 for k in range(3))]
        if len(xs) > 60:
            highlight = (xs[0] + xs[-1]) // 2
    return nonblack, label, highlight


def screendump(q, path):
    q.call("screendump", filename=path, format="ppm")
    for _ in range(50):  # the file is complete once its size matches the header
        try:
            w, h, px = read_ppm(path)
            if len(px) >= w * h * 3:
                return w, h, px
        except (OSError, ValueError):
            pass
        time.sleep(0.1)
    raise EnvError("screendump produced no image")


# ---- serial link -----------------------------------------------------------------------------
def frame(kind, seq, payload=b""):
    body = bytes([kind]) + seq.to_bytes(4, "big") + payload
    body += zlib.crc32(body).to_bytes(4, "big")
    out = bytearray([0x7E])
    for b in body:
        out += bytes([0x7D, b ^ 0x20]) if b in (0x7E, 0x7D) else bytes([b])
    return bytes(out) + b"\x7e"


def parse(buf):
    for chunk in buf.split(b"\x7e"):
        if len(chunk) < 9:
            continue
        body, esc_ = bytearray(), False
        for b in chunk:
            if esc_:
                body.append(b ^ 0x20)
                esc_ = False
            elif b == 0x7D:
                esc_ = True
            else:
                body.append(b)
        if len(body) >= 9 and zlib.crc32(bytes(body[:-4])).to_bytes(4, "big") == bytes(body[-4:]):
            yield body[0], int.from_bytes(body[1:5], "big"), bytes(body[5:-4])


def wait_agent(conn, deadline):
    sid = int.from_bytes(os.urandom(4), "big")
    conn.settimeout(0.25)
    rx, acked, last = b"", False, 0.0
    while time.time() < deadline:
        if not acked and time.time() - last > 0.25:
            try:
                conn.sendall(frame(RESET, sid))
            except socket.timeout:  # the guest's UART is not draining yet; retry next round
                pass
            last = time.time()
        try:
            chunk = conn.recv(65536)
            if not chunk:
                raise CheckError("serial link closed (QEMU gone)")
            rx += chunk
        except socket.timeout:
            pass
        for kind, seq, payload in parse(rx):
            if not acked and kind == ACK and seq == sid:
                acked = True
            if acked and kind == DATA and seq == 0:
                conn.sendall(frame(ACK, 0))
                if payload != READY:
                    raise CheckError(f"first DATA frame is {payload[:40]!r}, not NESTLET_READY_V1")
                return
    raise CheckError("agent did not answer " + ("with READY" if acked else "(no ACK to RESET)")
                     + f" ({len(rx)} serial bytes seen)")


# ---- driver ----------------------------------------------------------------------------------
def check_picker(q, work, deadline, log):
    seen = False
    shot = os.path.join(work, "screen.ppm")
    while time.time() < deadline:
        w, h, px = screendump(q, shot)
        nonblack, label, hl = analyse(w, h, px)
        seen = seen or nonblack
        if label:
            return w, h, px, label, hl
        time.sleep(1.5)
    raise CheckError("picker did not list a macOS entry before the deadline ("
                     + ("screen showed something else/EFI only" if seen else "screen stayed black") + ")")


def select_and_enter(q, work, label, hl):
    """Move the selection onto macOS and press Enter until the picker is gone.

    OpenCore may show the picker before it takes keyboard input, so an Enter is only counted
    once the macOS label has disappeared; otherwise the selection is redone."""
    shot = os.path.join(work, "screen.ppm")
    for _ in range(8):
        if hl is None:
            raise CheckError("cannot tell which picker entry is selected")
        target = label[0] + 17  # centre of the label
        q.key("ret" if abs(hl - target) < 60 else ("right" if hl < target else "left"))
        time.sleep(2)
        w, h, px = screendump(q, shot)
        _, label2, hl2 = analyse(w, h, px)
        if label2 is None:
            return
        label, hl = label2, hl2
    raise CheckError("picker still showing after repeated selection of macOS")


def run(a):
    for name in ("qemu", "disk", "loader", "code", "vars"):
        if not os.path.exists(getattr(a, name)):
            raise EnvError(f"--{name}: {getattr(a, name)} does not exist")
    for name in ("disk", "loader", "code", "vars"):
        setattr(a, name, os.path.abspath(getattr(a, name)))
    if not os.access("/dev/kvm", os.R_OK | os.W_OK):
        raise EnvError("cannot open /dev/kvm")
    try:
        if open("/sys/module/kvm/parameters/ignore_msrs").read().strip() != "Y":
            raise EnvError("macOS guests need kvm.ignore_msrs=Y")
    except OSError as e:
        raise EnvError(f"cannot read kvm ignore_msrs: {e}")
    qemu_img = a.qemu_img or os.path.join(os.path.dirname(os.path.abspath(a.qemu)), "qemu-img")
    if not os.path.exists(qemu_img):
        qemu_img = shutil.which("qemu-img")
    if not qemu_img:
        raise EnvError("qemu-img not found (use --qemu-img)")

    work = tempfile.mkdtemp(prefix="nestlet-boot-check-", dir=a.workdir)
    proc = server = conn = q = None
    try:
        vars_ = os.path.join(work, "vars.fd")
        shutil.copyfile(a.vars, vars_)
        overlay = os.path.join(work, "disk.qcow2")
        r = subprocess.run([qemu_img, "create", "-q", "-f", "qcow2", "-b", a.disk, "-F", a.disk_format,
                            overlay], capture_output=True, text=True)
        if r.returncode:
            raise EnvError("qemu-img create: " + r.stderr.strip())
        control, qmp = os.path.join(work, "control.sock"), os.path.join(work, "qmp.sock")
        server = socket.socket(socket.AF_UNIX)  # the host listens, QEMU connects (as in Nestlet)
        server.bind(control)
        server.listen(1)
        argv = build_argv(a, overlay, "qcow2", vars_, control, qmp)
        errlog = open(os.path.join(work, "qemu.err"), "wb")
        t0 = time.time()
        proc = subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=errlog)
        try:
            q = Qmp(qmp, proc, t0 + 15)
        except EnvError as e:
            raise EnvError(f"{e}: {open(os.path.join(work, 'qemu.err')).read()[-500:].strip()}")
        results = []

        def report(name, ok, t, msg):
            line = f"{name}: {'PASS' if ok else 'FAIL'} ({t:.1f}s) {msg}"
            print(line, flush=True)
            results.append(ok)

        try:
            w, h, px, label, hl = check_picker(q, work, t0 + a.timeout / 2, None)
            report("picker", True, time.time() - t0, f"macOS entry listed (screen {w}x{h})")
        except CheckError as e:
            report("picker", False, time.time() - t0, str(e))
            print("agent: FAIL (0.0s) skipped, picker check failed")
            return 1
        t1 = time.time()
        try:
            select_and_enter(q, work, label, hl)
            server.settimeout(max(1.0, t0 + a.timeout - time.time()))
            try:
                conn, _ = server.accept()
            except socket.timeout:
                raise CheckError("QEMU never opened the serial link")
            wait_agent(conn, t0 + a.timeout)
            report("agent", True, time.time() - t1, "first DATA frame was NESTLET_READY_V1")
        except CheckError as e:
            report("agent", False, time.time() - t1, str(e))
        return 0 if all(results) and len(results) == 2 else 1
    finally:
        if q is not None:
            try:
                q.call("quit")
            except Exception:
                pass
        if proc is not None:
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()  # only our own PID
                proc.wait()
        for s in (conn, server):
            if s is not None:
                s.close()
        shutil.rmtree(work, ignore_errors=True)


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--qemu", required=True)
    p.add_argument("--qemu-img", help="default: next to --qemu, else PATH")
    p.add_argument("--disk", required=True)
    p.add_argument("--disk-format", choices=["raw", "qcow2"], default="raw")
    p.add_argument("--loader", required=True, help="OpenCore loader disk (raw)")
    p.add_argument("--code", required=True, help="OVMF code")
    p.add_argument("--vars", required=True, help="OVMF vars (a copy is used)")
    p.add_argument("--smc-osk", required=True)
    p.add_argument("--memory-mib", type=int, default=6144)
    p.add_argument("--cpus", type=int, default=4)
    p.add_argument("--machine", default="q35")
    p.add_argument("--cpu-model", default=CPU_MODEL)
    p.add_argument("--timeout", type=float, default=180, help="whole run; the picker gets half of it")
    p.add_argument("--workdir", help="parent dir for the temporary files")
    p.add_argument("--dry-run", action="store_true", help="print the QEMU argv and exit")
    a = p.parse_args()
    if a.dry_run:
        argv = build_argv(a, "<workdir>/disk.qcow2", "qcow2", "<workdir>/vars.fd",
                          "<workdir>/control.sock", "<workdir>/qmp.sock")
        print(printable(argv))
        return 0
    try:
        return run(a)
    except EnvError as e:
        print(f"environment error: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
