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
function join(a, b = 2, ...rest) {
  return [a, b, ...rest].join("-");
}
function checked(a, b) {
  if (b === undefined) {
    b = 5;
  }
  return a + b;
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
const later = (a, b, c) => {
  let a$1 = a === undefined ? a = 1 : a;
  let b$1 = b;
  let c$1 = c === undefined ? c = a$1 + 1 : c;
  return [a, b, c].join("/");
};
const o = { a: { b: null } };
console.log(firstBig([1, 5, 9], 4), firstBig([1], 4), firstEven(gen()), Box.of(7).value, o.a?.b?.c ?? "none");
try {
  null.x;
} catch ({ message }) {
  console.log(typeof message);
}
console.log(join.length, checked.length, later.length, join(1), join(1, 3, 4), checked(1), later(undefined, 8));
