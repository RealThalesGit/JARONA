// Shapes produced by JavaScript obfuscators and by QuickJS jump threading,
// as seen in real Frida agents.
"use strict";

// constants spelled as arithmetic
const SIZE = 9710 * -1 + 1 * 9117 + 521 * 9;
const SHIFT = 5897 + 1247 * -6 + 1591 * 1;
console.log(SIZE, SHIFT, -(-4271 * -2 + -2745 + -5789));

// try/catch inside an endless loop: the catch handler follows the back jump
function drain(chunks) {
  const out = [];
  let i = 0;
  while (!![]) {
    try {
      const c = chunks[i++];
      if (c.length === 0) break;
      out.push(c);
    } catch (e) {
      break;
    }
  }
  return out.join(",");
}
console.log(drain(["a", "b", "", "c"]), drain(["x"]));

// string array rotation (obfuscator.io)
function table() {
  const t = ["12", "foo", "7", "bar", "3"];
  table = function () {
    return t;
  };
  return table();
}
function lookup(i) {
  return table()[i];
}
(function (get, target) {
  const arr = get();
  while (!![]) {
    try {
      const v = parseInt(lookup(0)) * parseInt(lookup(2)) + parseInt(lookup(4));
      if (v === target) break;
      else arr.push(arr.shift());
    } catch (e) {
      arr.push(arr.shift());
    }
  }
})(table, 87);
console.log(table().join("|"));

// control flow flattening
function flat(log) {
  const order = "2|0|3|1".split("|");
  let n = 0;
  while (!![]) {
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
console.log(flat([]).join(" "));

// switch whose clauses jump straight to the function's return
const seen = [];
[0, 1, 2, 5].forEach(function (k) {
  switch (k) {
    case 0:
      seen.push("a");
      break;
    case 1:
      if (seen.length > 5) break;
      seen.push("b");
      break;
    case 2:
      seen.push("c");
      break;
  }
});
console.log(seen.join(""));

// early exit threaded onto the final return
const widths = [];
[{ w: 2, n: 1 }, { w: 3, n: 0 }, { w: 4 }].forEach(function (o) {
  if (o.n !== undefined) {
    if (!(o.n > 0)) return;
    widths.push(o.w * 2);
  } else {
    widths.push(o.w);
  }
});
console.log(widths.join(","));

// strict assignment to an undeclared global
globalThis.counter = 0;
function bump(x) {
  if (!counter) counter = x;
  counter += 1;
  return counter;
}
console.log(bump(10), bump(10));

// if/else-if chain inside a loop: each branch jumps straight to the header
function utf8(bytes) {
  let out = "";
  let i = 0;
  const n = bytes.length;
  while (i < n) {
    const c = bytes[i++];
    if (c < 128) out += String.fromCharCode(c);
    else if (c > 191 && c < 224) {
      const d = bytes[i++];
      out += String.fromCharCode((c & 31) << 6 | d & 63);
    } else {
      const d = bytes[i++];
      const e = bytes[i++];
      out += String.fromCharCode((c & 15) << 12 | (d & 63) << 6 | e & 63);
    }
  }
  return out;
}
console.log(utf8([104, 105, 195, 169, 226, 130, 172]));

// try statements in both branches of an if
function pick(o, v) {
  let r = "";
  if (v <= 7) {
    try {
      r = o.a(v) ?? "";
    } catch (e) {}
  } else {
    try {
      r = o.b(v) ?? "";
    } catch (e) {}
  }
  return r || "none";
}
console.log(pick({ a: (v) => "a" + v }, 3), pick({ b: () => null }, 9), pick({}, 1));

// obfuscator.io base64 decoder: side effects inside an && operand
function b64(input) {
  const chars = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=";
  let output = "";
  for (let bc = 0, bs, buffer, idx = 0; (buffer = input.charAt(idx++)); ~buffer && ((bs = bc % 4 ? bs * 64 + buffer : buffer), bc++ % 4) ? (output += String.fromCharCode(255 & (bs >> ((-2 * bc) & 6)))) : 0) {
    buffer = chars.indexOf(buffer);
  }
  return output;
}
console.log(b64("aGVsbG8gd29ybGQ="));
