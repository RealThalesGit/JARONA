function add(a, b) {
  return a + b + counter;
}
async function main() {
  const out = [];
  for await (const v of [Promise.resolve(7), 8]) {
    out.push(v);
  }
  try {
    await import("./missing.js", { with: { type: "json" } });
  } catch (e) {
    out.push("no module");
  }
  return out;
}
var counter = 1;
let big = -(2n ** 70n);
const table = { k: 1, n: [5, 6] };
const key = "k";
table[key] += 4;
table[key]++;
class Base {
  constructor(x) {
    this.x = x;
  }
}
class Derived extends Base {
  z = 3;
}
let [x, , y = 9, ...rest] = [1, 2, undefined, 4, 5];
main().then(out => console.log(out.join(",")));
console.log(add(2, 3), table.k, new Derived(4).x, x, y, rest, big, -3n);
