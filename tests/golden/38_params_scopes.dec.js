function f(a, b, _arg2) {
  let a$1 = a;
  let b$1 = b === undefined ? (b = a$1 * 2, b) : b;
  let { c = b$1 + 1 } = _arg2 === undefined ? {} : _arg2;
  return [a, b, c].join();
}
function g() {
  return arguments.length + [].slice.call(arguments).join("-");
}
function Ctor() {
  if (!new.target) {
    return "plain";
  }
  this.v = 1;
}
function fin() {
  try {
    return "a";
  } finally {
    console.log("cleanup");
  }
}
function over() {
  try {
    throw 1;
  } catch (e) {
    return e;
  } finally {
    console.log("over");
  }
}
console.log(f(1), f(1, 5), f(1, undefined, { c: 0 }));
console.log(g(1, 2, 3));
console.log(Ctor(), new Ctor().v);
if (g.length !== 0) {
  console.log("unreachable");
}
let r = 0;
let i = 0;
for (let j = 10; i < j; j--) {
  r += i * j;
  i += 2;
}
console.log(r);
const fns = [];
for (var k = 0; k < 3; k++) {
  fns.push(() => k);
}
console.log(fns.map(h => h()).join());
let cnt = 0;
for (let i$1 = 0; i$1 < 5; i$1++) {
  switch (i$1 % 3) {
    case 0:
      continue;
    case 1:
      cnt += 10;
      break;
    default:
      cnt += 1;
  }
  cnt += 100;
}
console.log(cnt);
console.log(fin(), over());
const big = 2n ** 64n - 1n;
console.log(big.toString(16), typeof big, -big);
let e = 3;
e **= 2;
e >>= 1;
e |= 8;
e ^= 1;
console.log(e, 3, !!e, ~e, +"4" + 1);
const nested = a => {
  if (a > 0) {
    if (a > 10) {
      return "big";
    }
    return "small";
  }
  if (a < 0) {
    return "neg";
  }
  return "zero";
};
console.log([-1, 0, 5, 50].map(nested).join());
for (const [key, val] of Object.entries({ x: 1, y: 2 })) {
  console.log(key + val);
}
for (const p in [7, 8]) {
  console.log(p);
}
const sym = Symbol("s");
const obj = { [sym]: 1, __proto__: { inh: true }, "quoted-key": 2, "0.5": "half" };
console.log(obj[sym], obj.inh, obj["quoted-key"], obj[0.5], Object.keys(obj));
