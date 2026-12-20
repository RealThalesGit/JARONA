const base = { greet() { return "hi"; } };
const child = { __proto__: base, greet() { return super.greet() + "!"; } };
console.log(child.greet());
class A { constructor() { this.kind = new.target.name; } get v() { return 1; } }
class B extends A { get v() { return super.v + 1; } set w(x) { super.w = x; } }
const Anon = class { m() { return "anon"; } };
console.log(new B().kind, new B().v, new Anon().m(), typeof class {});
function outer(x) { return function inner(y) { return () => x + y + arguments.length; }; }
console.log(outer(1)(2)());
let errs = [];
for (const v of [1, 2]) { try { throw v; } catch (e) { errs.push(() => e * 10); } }
console.log(errs.map(f => f()).join());
let n = 0;
do { n++; if (n === 2) continue; if (n > 4) break; } while (true);
console.log(n);
for (;;) { n--; if (n < 2) break; }
console.log(n);
const o = { a: { b: () => 5, arr: [1, 2] }, m() { return this; } };
const key = "arr";
console.log(o?.a?.[key]?.[1], o.a.b?.(), o.zz?.(), o.m?.().a.b(), delete o?.a?.zzz);
console.log(`outer ${`inner ${1 + 1}`} ${o.a ? "yes" : "no"}`);
console.log(/a.b/su.flags, "😀".length, [..."😀"].length, 1e21, 0.1 + 0.2, -0, 1 / -0, NaN, 0xff, 1_000);
let i = 3, acc = "";
while (i--) acc += i;
console.log(acc);
function sw(x, y) {
  switch (x) {
    case "a": {
      let t = y * 2;
      switch (y) { case 1: return "a1:" + t; default: break; }
      return "a:" + t;
    }
    default:
      return "def";
    case "b":
      return "b";
  }
}
console.log(sw("a", 1), sw("a", 2), sw("b"), sw("z"));
function* g() { try { yield 1; yield 2; } finally { console.log("gen cleanup"); } }
for (const v of g()) { console.log(v); break; }
const tf = () => { try { throw new Error("x"); } finally { return "finally wins"; } };
console.log(tf());
var x = 10; { let x = 20; console.log(x); } console.log(x);
console.log(typeof notDefined, (function () { return typeof this; })(), [1, [2, [3]]].flat(Infinity));
