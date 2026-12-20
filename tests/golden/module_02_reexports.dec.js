/* ===== Module: lib.js ===== */
function greet(n) {
  return `hello ${n}`;
}
function bump() {
  counter++;
  return counter;
}
const PI = 3.14;
let counter = 0;
class Box {
  constructor(v) {
    this.v = v;
  }
  get() {
    return this.v;
  }
}
const hidden = 42;
export { greet as default, PI, counter, bump, Box, hidden as answer };

/* ===== Module: util.js ===== */
const twice = x => x * 2;
export { twice };
export { default as hi } from "./lib.js";
export * as libns from "./lib.js";
export * from "./lib.js";

/* ===== Module: main.js ===== */
import greet, { PI, counter, bump, Box, answer } from "./lib.js";
import * as U from "./util.js";
import { twice as dbl } from "./util.js";
console.log(greet("x"), PI, counter, bump(), counter, new Box(3).get(), answer);
console.log(U.twice(4), dbl(5), U.hi("y"), U.libns.PI, Object.keys(U).sort().join());
const res = await Promise.resolve("tla");
console.log(res, import.meta.url.length > 0);
export default class extends Box {}
