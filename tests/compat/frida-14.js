// Compiled by the revisions of Frida's QuickJS fork of these releases:
// frida-14.bin (14.0, ec2798d), frida-15.bin (15.1.17, 5d4e8de; 16.0, a3303a2, writes the same).
"use strict";
function firstBig(list, min) {
  for (const x of list) {
    if (x > min) return x;
  }
  return -1;
}
function* gen() { yield 1; yield 2; yield 3; }
function firstEven(g) {
  for (const v of g) {
    if (v % 2 === 0) return v * 10;
  }
  return 0;
}
class Box {
  #v;
  constructor(v) { this.#v = v; }
  get value() { return this.#v; }
  static of(v) { return new Box(v); }
}
function join(a, b = 2, ...rest) { return [a, b, ...rest].join("-"); }
function checked(a, b) { if (b === undefined) b = 5; return a + b; }
const later = (a = 1, b, c = a + 1) => [a, b, c].join("/");
const o = { a: { b: null } };
console.log(firstBig([1, 5, 9], 4), firstBig([1], 4), firstEven(gen()), Box.of(7).value, o.a?.b?.c ?? "none");
try { null.x; } catch ({ message }) { console.log(typeof message); }
console.log(join.length, checked.length, later.length, join(1), join(1, 3, 4), checked(1), later(undefined, 8));
