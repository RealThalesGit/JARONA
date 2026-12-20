#!/usr/bin/env python3
"""Recover the scripts a Frida runtime holds, in one command.

Attaches to a process (or runs a script locally in a Frida gadget), pulls
its memory to this machine over Frida's own channel, and decompiles what it
finds with `jarona-decompile --heap` (live functions) and `--scan`
(serialised byte code still in memory).

Device (frida-server on the device, or a gadget in "listen" mode):
    jarona-frida.py -U -n Game                 attach by name (USB device)
    jarona-frida.py -U -f com.example.game     spawn the app, let it run
    jarona-frida.py -H 192.168.0.5 -n Gadget   gadget listening on the network
    jarona-frida.py -U -n Game --load agent.so load a script first, then dump

Local (no device: the script runs on this machine in a Frida gadget of the
right release, downloaded from github.com/frida once and cached; no
network for the script unless --allow-network; no Python Frida needed):
    jarona-frida.py --local libscript.so

Results go to OUTDIR (default ./jarona-out/<target>-<time>/):
    heap.js   scripts rebuilt from live functions
    scan.js   serialised byte code found in memory (if any)
    loaded.js the file given to --local / --load, decompiled directly
    log.txt   what was found; console output of a loaded script

Requires: for devices, `pip install frida` (same major version as the
device's Frida); for --local, Linux x86_64 with `unshare`;
and jarona-decompile (built in ../target/release, on PATH, or JARONA_BIN).
"""

import argparse
import json
import lzma
import os
import re
import shutil
import socket
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
AGENT = HERE / "frida-dump.js"
CHUNK = 4 << 20

# Gadget releases for --local, by the QuickJS release a script was built for.
GADGET_OLD = "16.1.11"  # QuickJS 2023 atoms ("frida-2023")
GADGET_NEW = "16.7.19"  # QuickJS 2024 atoms ("frida")


def die(msg):
    print(f"jarona-frida: {msg}", file=sys.stderr)
    sys.exit(1)


def find_jarona():
    for c in (os.environ.get("JARONA_BIN"), HERE.parent / "target/release/jarona-decompile",
              shutil.which("jarona-decompile")):
        if c and Path(c).is_file() and os.access(c, os.X_OK):
            return str(c)
    die("jarona-decompile not found: run `cargo build --release` or set JARONA_BIN")


def need_frida():
    try:
        import frida  # noqa: F401
    except ImportError:
        die("the Frida Python bindings are missing: pip install frida")
    import frida
    return frida


class Log:
    def __init__(self):
        self.lines = []

    def __call__(self, msg):
        print(msg, file=sys.stderr)
        self.lines.append(msg)


# ------------------------------------------------------------------ dump ---

def pull(session, out, all_ranges, log):
    """Copy the process memory to OUT / OUT.map through frida-dump.js."""
    agent = session.create_script(AGENT.read_text(encoding="utf-8"))
    agent.load()
    api = agent.exports_sync if hasattr(agent, "exports_sync") else agent.exports
    ranges = api.ranges(all_ranges)
    total_size = sum(r["size"] for r in ranges)
    log(f"pulling {total_size / 1e6:.1f} MB from {len(ranges)} ranges")
    written = 0
    t0 = time.time()
    with open(out, "wb") as data, open(str(out) + ".map", "w") as mp:
        for r in ranges:
            base = int(r["base"], 16)
            run_start, run_addr = None, None

            def flush():
                nonlocal run_start
                if run_start is not None:
                    line = f"0x{run_start:x} 0x{run_addr:x} {written - run_start} {r['prot']} {r['file']}"
                    mp.write(line.rstrip() + "\n")
                run_start = None

            for off in range(0, r["size"], CHUNK):
                n = min(CHUNK, r["size"] - off)
                chunk = api.read(hex(base + off), n)
                if chunk is None:
                    flush()
                    continue
                if run_start is None:
                    run_start, run_addr = written, base + off
                data.write(chunk)
                written += len(chunk)
            flush()
            if sys.stderr.isatty():
                print(f"\r  {written / 1e6:.1f} / {total_size / 1e6:.1f} MB", end="", file=sys.stderr)
    if sys.stderr.isatty():
        print(file=sys.stderr)
    log(f"pulled {written / 1e6:.1f} MB in {time.time() - t0:.1f} s")
    agent.unload()


def decompile(jarona, dump, outdir, all_scripts, log):
    found = False
    heap_cmd = [jarona, "--heap", "-d", str(dump), "-o", str(outdir / "heap.js")]
    if all_scripts:
        heap_cmd.append("--all")
    r = subprocess.run(heap_cmd, capture_output=True, text=True)
    for line in r.stderr.splitlines():
        log("  " + line)
    if r.returncode == 0:
        found = True
        log(f"wrote {outdir / 'heap.js'}")
    else:
        (outdir / "heap.js").unlink(missing_ok=True)
    r = subprocess.run([jarona, "--scan", "-d", str(dump), "-o", str(outdir / "scan.js")],
                       capture_output=True, text=True)
    hits = [l for l in r.stderr.splitlines() if l.startswith("info: #")]
    # Frida's own runtime is compiled in: only report other programs
    user = [l for l in hits if not re.search(r"source /?(_|frida/)", l)]
    if r.returncode == 0 and user:
        found = True
        for line in user:
            log("  " + line)
        log(f"wrote {outdir / 'scan.js'} (serialised byte code still in memory)")
    else:
        (outdir / "scan.js").unlink(missing_ok=True)
    if not found:
        log("no script found: was it loaded and running when the memory was pulled?")
    return found


BUSY = object()


def proc_dump(pid, out, all_ranges, log):
    """Dump from outside the process (tools/proc-dump.py)."""
    import importlib.util
    spec = importlib.util.spec_from_file_location("proc_dump", HERE / "proc-dump.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    mod.dump(pid, str(out), all_ranges)
    log(f"dumped process {pid} from outside")


def load_script(session, path, log):
    data = Path(path).read_bytes()
    # QuickJS byte code starts with its version byte (1, 2, 0x41, 0x42 ...);
    # source text never starts with a control character
    is_text = not data or data[0] >= 0x09 and b"\0" not in data[:4096]
    if is_text:
        script = session.create_script(data.decode("utf-8", "replace"), name=Path(path).stem)
    else:
        script = session.create_script_from_bytes(data, name=Path(path).stem)

    def on_message(msg, _data):
        if msg.get("type") == "error":
            log(f"[script error] {msg.get('description')}")
        else:
            log(f"[script] {msg.get('payload')}")

    script.on("message", on_message)
    if hasattr(script, "set_log_handler"):
        script.set_log_handler(lambda level, text: log(f"[{level}] {text}"))
    try:
        script.load()
    except Exception as e:  # frida.TransportError: load did not return
        if "timeout" not in str(e):
            raise
        log(f"{path} is still running its top level (it keeps Frida's JavaScript thread busy)")
        return BUSY
    log(f"loaded {path}")
    return script


# ----------------------------------------------------------------- local ---

def script_flavour(jarona, path):
    r = subprocess.run([jarona, "-s", str(path)], capture_output=True, text=True)
    m = re.search(r"atom flavour:\s*(\S+)", r.stderr)
    return m.group(1) if m else None


def gadget(version, arch, log):
    cache = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache")) / "jarona"
    so = cache / f"frida-gadget-{version}-{arch}.so"
    if so.is_file():
        return so
    url = f"https://github.com/frida/frida/releases/download/{version}/frida-gadget-{version}-{arch}.so.xz"
    log(f"downloading {url}")
    cache.mkdir(parents=True, exist_ok=True)
    with urllib.request.urlopen(url) as resp:
        raw = lzma.decompress(resp.read())
    tmp = so.with_suffix(".part")
    tmp.write_bytes(raw)
    tmp.replace(so)
    return so


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def sandbox_ok():
    try:
        return subprocess.run(["unshare", "-rn", "true"], capture_output=True).returncode == 0
    except FileNotFoundError:
        return False


def run_local(args, jarona, outdir, log):
    """Run the script in a gadget on this machine (no network unless
    --allow-network) and dump the process from outside: this works even
    while the script's top level is still running."""
    flavour = script_flavour(jarona, args.local)
    if flavour is None:
        log("warning: not QuickJS byte code (source text?): using the newest gadget")
    version = args.gadget or (GADGET_OLD if flavour and flavour.endswith("2023") else GADGET_NEW)
    log(f"script atoms: {flavour or '?'} -> Frida gadget {version}")
    prefix = []
    if not args.allow_network:
        if not sandbox_ok():
            die("cannot isolate the script from the network (`unshare -rn` failed): "
                "pass --allow-network to run it anyway")
        prefix = ["unshare", "-rn"]
        log("network: off (the script runs in its own network namespace)")
    else:
        log("network: ON (--allow-network): the script can reach the Internet")
    so = gadget(version, "linux-x86_64", log)
    work = outdir.resolve() / "gadget"
    work.mkdir(parents=True, exist_ok=True)
    shutil.copy(so, work / "gadget.so")
    shutil.copy(args.local, work / "agent.js")
    (work / "gadget.config").write_text(
        json.dumps({"interaction": {"type": "script", "path": str(work / "agent.js"), "on_change": "ignore"}}))
    console = open(outdir / "console.txt", "wb")
    # the gadget goes into the last program only (`unshare` cannot create a
    # namespace once the gadget has started its threads)
    cmd = prefix + ["env", f"LD_PRELOAD={work / 'gadget.so'}", "sleep", "100000"]
    host = subprocess.Popen(cmd, stdout=console, stderr=subprocess.STDOUT)
    try:
        log(f"letting it run for {args.wait} s")
        time.sleep(args.wait)
        if host.poll() is not None:
            die(f"the process ended early (status {host.returncode}): see {outdir / 'console.txt'}")
        dump = outdir / "mem.dump"
        proc_dump(host.pid, dump, args.all_ranges, log)
    finally:
        host.kill()
        host.wait()
        console.close()
        shutil.rmtree(work, ignore_errors=True)
    out = (outdir / "console.txt").read_text(encoding="utf-8", errors="replace").strip()
    if out:
        log("script console output: " + str(outdir / "console.txt"))
    return dump


# ---------------------------------------------------------------- device ---

def run_device(args, frida, outdir, log):
    if args.host:
        device = frida.get_device_manager().add_remote_device(args.host)
    elif args.device:
        device = frida.get_device(args.device, timeout=10)
    elif args.usb:
        device = frida.get_usb_device(timeout=10)
    else:
        device = frida.get_local_device()
    spawned = None
    if args.spawn:
        spawned = device.spawn([args.spawn])
        session = device.attach(spawned)
    else:
        target = args.pid if args.pid is not None else args.name
        session = device.attach(target)
    script = load_script(session, args.load, log) if args.load else None
    if script is BUSY:
        die("the script keeps Frida's JavaScript thread busy, so the memory cannot be pulled "
            "through Frida: dump the process with tools/proc-dump.py (root) and run "
            "jarona-decompile --heap on the dump")
    if spawned is not None:
        device.resume(spawned)
    log(f"letting it run for {args.wait} s")
    time.sleep(args.wait)
    dump = outdir / "mem.dump"
    pull(session, dump, args.all_ranges, log)
    del script
    session.detach()
    return dump


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    where = ap.add_argument_group("device")
    where.add_argument("-U", "--usb", action="store_true", help="USB device")
    where.add_argument("-H", "--host", help="remote frida-server or listening gadget (host[:port])")
    where.add_argument("-D", "--device", help="device id")
    what = ap.add_argument_group("target")
    what.add_argument("-n", "--name", help="attach to the process with this name")
    what.add_argument("-p", "--pid", type=int, help="attach to this process id")
    what.add_argument("-f", "--spawn", help="spawn this program / app identifier")
    what.add_argument("--local", metavar="SCRIPT", help="run SCRIPT here in a Frida gadget instead")
    ap.add_argument("--load", metavar="SCRIPT", help="load SCRIPT into the target before dumping")
    ap.add_argument("--gadget", metavar="VERSION", help=f"--local: gadget release (default by script: "
                    f"{GADGET_OLD} or {GADGET_NEW})")
    ap.add_argument("--allow-network", action="store_true",
                    help="--local: let the script use the network (off by default: scripts may "
                    "download and run code)")
    ap.add_argument("--wait", type=float, default=5.0, help="seconds to let the scripts run first (default 5)")
    ap.add_argument("--all-ranges", action="store_true", help="also pull read-only mappings (libraries)")
    ap.add_argument("--all", action="store_true", help="also print Frida's own runtime scripts")
    ap.add_argument("--keep-dump", action="store_true", help="keep mem.dump / mem.dump.map")
    ap.add_argument("-o", "--outdir", help="output directory")
    args = ap.parse_args()

    targets = [x is not None for x in (args.name, args.pid, args.spawn, args.local)]
    if sum(targets) != 1:
        ap.error("give exactly one of -n, -p, -f, --local")
    if args.local and (args.usb or args.host or args.device):
        ap.error("--local runs on this machine: no device options")

    frida = None if args.local else need_frida()
    jarona = find_jarona()
    label = Path(args.local).stem if args.local else str(args.name or args.spawn or args.pid)
    safe = re.sub(r"[^\w.-]", "_", label)
    outdir = Path(args.outdir or Path("jarona-out") / f"{safe}-{time.strftime('%Y%m%d-%H%M%S')}")
    outdir.mkdir(parents=True, exist_ok=True)
    log = Log()
    log(f"output in {outdir}" + (f", frida {frida.__version__}" if frida else ""))
    try:
        dump = run_local(args, jarona, outdir, log) if args.local else run_device(args, frida, outdir, log)
        ok = decompile(jarona, dump, outdir, args.all, log)
        loaded = args.local or args.load
        if loaded:
            # the file itself, top level included (heap.js has what exists
            # only at run time: decrypted payloads, eval'd code)
            r = subprocess.run([jarona, "-d", loaded, "-o", str(outdir / "loaded.js")], capture_output=True, text=True)
            if r.returncode == 0:
                log(f"wrote {outdir / 'loaded.js'} (the loaded file itself)")
        if not args.keep_dump:
            dump.unlink(missing_ok=True)
            Path(str(dump) + ".map").unlink(missing_ok=True)
    except Exception as e:
        if frida is None or not isinstance(e, (frida.ServerNotRunningError, frida.ProcessNotFoundError,
                                               frida.InvalidArgumentError, frida.TransportError)):
            raise
        die(f"frida: {e}")
    finally:
        (outdir / "log.txt").write_text("\n".join(log.lines) + "\n", encoding="utf-8")
    sys.exit(0 if ok else 2)


if __name__ == "__main__":
    main()
