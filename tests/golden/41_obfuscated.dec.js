"use strict";
function drain(chunks) {
  const out = [];
  let i = 0;
  while (true) {
    try {
      const c = chunks[i++];
      if (c.length === 0) {
        break;
      }
      out.push(c);
    } catch (e) {
      break;
    }
  }
  return out.join(",");
}
function table() {
  const t = ["12", "foo", "7", "bar", "3"];
  table = function() {
    return t;
  };
  return table();
}
function lookup(i) {
  return table()[i];
}
function flat(log) {
  const order = "2|0|3|1".split("|");
  let n = 0;
  while (true) {
    switch (order[n++]) {
      case "0":
        log.push("zero");
        continue;
      case "1":
        log.push("one");
        continue;
      case "2":
        log.push("two");
        continue;
      case "3":
        log.push("three");
        continue;
    }
    break;
  }
  return log;
}
function bump(x) {
  if (!counter) {
    counter = x;
  }
  counter += 1;
  return counter;
}
function utf8(bytes) {
  let out = "";
  let i = 0;
  const n = bytes.length;
  while (i < n) {
    const c = bytes[i++];
    if (c < 128) {
      out += String.fromCharCode(c);
    } else if (c > 191 && c < 224) {
      const d = bytes[i++];
      out += String.fromCharCode((c & 31) << 6 | d & 63);
    } else {
      const d$1 = bytes[i++];
      const e = bytes[i++];
      out += String.fromCharCode((c & 15) << 12 | (d$1 & 63) << 6 | e & 63);
    }
  }
  return out;
}
function pick(o, v) {
  let r = "";
  if (v <= 7) {
    try {
      r = o.a(v) ?? "";
    } catch (e) {}
  } else {
    try {
      r = o.b(v) ?? "";
    } catch (e$1) {}
  }
  return r || "none";
}
function b64(input) {
  const chars = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=";
  let output = "";
  let bc = 0;
  let bs = undefined;
  let buffer = undefined;
  let idx = 0;
  while (buffer = input.charAt(idx++)) {
    buffer = chars.indexOf(buffer);
    ~buffer && (bs = bc % 4 ? bs * 64 + buffer : buffer, bc++ % 4) ? output += String.fromCharCode(255 & bs >> (-2 * bc & 6)) : 0;
  }
  return output;
}
const SIZE = 4096;
const SHIFT = 6;
console.log(SIZE, SHIFT, -8);
console.log(drain(["a", "b", "", "c"]), drain(["x"]));
(function(get, target) {
  const arr = get();
  while (true) {
    try {
      const v = parseInt(lookup(0)) * parseInt(lookup(2)) + parseInt(lookup(4));
      if (v === target) {
        return;
      }
      arr.push(arr.shift());
    } catch (e) {
      arr.push(arr.shift());
    }
  }
}(table, 87));
console.log(table().join("|"));
console.log(flat([]).join(" "));
const seen = [];
[0, 1, 2, 5].forEach(function(k) {
  switch (k) {
    case 0:
      seen.push("a");
      break;
    case 1:
      if (seen.length > 5) {
        break;
      }
      seen.push("b");
      break;
    case 2:
      seen.push("c");
  }
});
console.log(seen.join(""));
const widths = [];
[{ w: 2, n: 1 }, { w: 3, n: 0 }, { w: 4 }].forEach(function(o) {
  if (o.n !== undefined) {
    if (!(o.n > 0)) {
      return;
    }
    widths.push(o.w * 2);
    return;
  }
  widths.push(o.w);
});
console.log(widths.join(","));
globalThis.counter = 0;
console.log(bump(10), bump(10));
console.log(utf8([104, 105, 195, 169, 226, 130, 172]));
console.log(pick({ a: v => "a" + v }, 3), pick({ b: () => null }, 9), pick({}, 1));
console.log(b64("aGVsbG8gd29ybGQ="));
