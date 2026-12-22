// Byte code of QuickJS 2025-04-26 (version 4), 2025-09-13 and 2026-06-04
// (version 5): see quickjs-2025-04-26.bin (without the import options, which
// that release lacks), quickjs-2025-09-13.bin,
// quickjs-2026-06-04.bin.  frida-17.bin is frida-17.js compiled by
// Frida 17.32.1 (QuickJS 2026 with Frida's atom set).
var counter = 1;
let big = -(2n ** 70n);
const table = { k: 1, n: [5, 6] };
const key = "k";
table[key] += 4;
table[key]++;
function add(a, b) {
  return a + b + counter;
}
class Base {
  constructor(x) {
    this.x = x;
  }
}
class Derived extends Base {
  z = 3;
}
let [x, , y = 9, ...rest] = [1, 2, undefined, 4, 5];
async function main() {
  const out = [];
  for await (const v of [Promise.resolve(7), 8]) out.push(v);
  try {
    await import("./missing.js", { with: { type: "json" } });
  } catch (e) {
    out.push("no module");
  }
  return out;
}
main().then((out) => console.log(out.join(",")));
console.log(add(2, 3), table.k, new Derived(4).x, x, y, rest, big, -3n);
