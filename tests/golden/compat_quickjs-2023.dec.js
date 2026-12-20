"use strict";
function firstBig(list, min) {
  for (const x of list) {
    if (x > min) {
      return x;
    }
  }
  return -1;
}
function* gen() {
  yield 1;
  yield 2;
  yield 3;
}
function firstEven(g) {
  for (const v of g) {
    if (v % 2 === 0) {
      return v * 10;
    }
  }
  return 0;
}
class Box {
  constructor(v) {
    this.#v = v;
  }
  #v;
  get value() {
    return this.#v;
  }
  static of(v) {
    return new Box(v);
  }
}
const o = { a: { b: null } };
console.log(firstBig([1, 5, 9], 4), firstBig([1], 4), firstEven(gen()), Box.of(7).value, o.a?.b?.c ?? "none");
try {
  null.x;
} catch ({ message }) {
  console.log(typeof message);
}
