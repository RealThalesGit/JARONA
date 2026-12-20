/*
 * Dump the memory of the current process for `jarona-decompile --heap`
 * (and `--scan`).
 *
 * A script that Frida has loaded exists only as live QuickJS objects: the
 * serialised byte code is freed once it is read.  `--heap` rebuilds the
 * scripts from those objects, so the dump must include Frida's own heap,
 * which `Process.enumerateRanges()` hides; this script reads the ranges
 * from /proc/self/maps instead.
 *
 * Frida CLI:
 *   frida -U -n <process> -l tools/frida-dump.js -P '{"path":"/data/local/tmp/mem.dump"}'
 *
 * Frida gadget, next to the script to recover (interaction type
 * "script-directory"; Gadget loads every .js file of the directory):
 *   scripts/agent.js          the script (byte code is fine)
 *   scripts/zz-dump.js        this file
 *   scripts/zz-dump.config    {"parameters": {"path": "/sdcard/Download/mem.dump"}}
 *
 * Parameters (all optional):
 *   path        output file (default /data/local/tmp/jarona-<pid>.dump)
 *   all         true: also read-only mappings (libraries; much larger)
 *   delay       milliseconds to wait before dumping, so the other scripts
 *               finish loading (default 3000)
 *
 * Writes <path> (the bytes) and <path>.map (one line per range:
 * `<file offset> <address> <size> <protection> [path]`).  Then:
 *   adb pull /sdcard/Download/mem.dump /sdcard/Download/mem.dump.map .
 *   jarona-decompile --heap -d mem.dump > recovered.js
 *
 * Works with Frida 16 and 17.
 */

"use strict";

var CHUNK = 1 << 20;

function libc(name, ret, args) {
  var p =
    typeof Module.findGlobalExportByName === "function"
      ? Module.findGlobalExportByName(name)
      : Module.findExportByName(null, name);
  return p === null ? null : new NativeFunction(p, ret, args);
}

function readText(path) {
  var open = libc("open", "int", ["pointer", "int"]);
  var read = libc("read", "long", ["int", "pointer", "ulong"]);
  var close = libc("close", "int", ["int"]);
  var fd = open(Memory.allocUtf8String(path), 0);
  if (fd < 0) {
    throw new Error("cannot open " + path);
  }
  var buf = Memory.alloc(65536);
  var parts = [];
  for (;;) {
    var n = Number(read(fd, buf, 65536));
    if (n <= 0) {
      break;
    }
    parts.push(buf.readByteArray(n));
  }
  close(fd);
  var text = "";
  parts.forEach(function (p) {
    var u8 = new Uint8Array(p);
    for (var i = 0; i < u8.length; i++) {
      text += String.fromCharCode(u8[i]);
    }
  });
  return text;
}

function ranges(all) {
  var out = [];
  readText("/proc/self/maps")
    .split("\n")
    .forEach(function (line) {
      var m = /^([0-9a-f]+)-([0-9a-f]+) (\S+) \S+ \S+ \S+\s*(.*)$/.exec(line);
      if (m === null || m[3][0] !== "r") {
        return;
      }
      var file = m[4];
      // kernel pages and device memory (GPU buffers and the like)
      if (/^\[(vvar|vsyscall|vvar_vclock)\]/.test(file) || /^\/dev\/(?!ashmem)/.test(file)) {
        return;
      }
      if (!all && m[3][1] !== "w") {
        return;
      }
      // addresses stay below 2^53: exact as numbers
      var size = parseInt(m[2], 16) - parseInt(m[1], 16);
      out.push({ base: ptr("0x" + m[1]), size: size, prot: m[3].slice(0, 3), file: file });
    });
  return out;
}

function dump(params) {
  params = params || {};
  var path = params.path || "/data/local/tmp/jarona-" + Process.id + ".dump";
  var out = new File(path, "wb");
  var map = new File(path + ".map", "w");
  var offset = 0;
  var list = ranges(params.all === true);
  list.forEach(function (r) {
    var start = -1; // start of the current run of readable chunks
    var startAddr = null;
    function flush(endOffset) {
      if (start >= 0) {
        map.write("0x" + start.toString(16) + " " + startAddr + " " + (endOffset - start) + " " + r.prot + (r.file ? " " + r.file : "") + "\n");
      }
      start = -1;
    }
    for (var done = 0; done < r.size; done += CHUNK) {
      var n = Math.min(CHUNK, r.size - done);
      var bytes = null;
      try {
        bytes = r.base.add(done).readByteArray(n);
      } catch (e) {
        // unreadable chunk (guard page, mapping gone): end the run here
      }
      if (bytes === null) {
        flush(offset);
        continue;
      }
      if (start < 0) {
        start = offset;
        startAddr = r.base.add(done);
      }
      out.write(bytes);
      offset += n;
    }
    flush(offset);
  });
  out.close();
  map.close();
  console.log("[jarona] wrote " + offset + " bytes from " + list.length + " ranges to " + path);
  return path;
}

rpc.exports = {
  init: function (stage, params) {
    var delay = params && typeof params.delay === "number" ? params.delay : 3000;
    setTimeout(function () {
      try {
        dump(params);
      } catch (e) {
        console.log("[jarona] dump failed: " + e.stack);
      }
    }, delay);
  },
  dump: dump,
  // used by tools/jarona-frida.py, which pulls the memory to the host
  ranges: function (all) {
    return ranges(all === true).map(function (r) {
      return { base: r.base.toString(), size: r.size, prot: r.prot, file: r.file };
    });
  },
  read: function (base, size) {
    try {
      return ptr(base).readByteArray(size);
    } catch (e) {
      return null;
    }
  },
};
