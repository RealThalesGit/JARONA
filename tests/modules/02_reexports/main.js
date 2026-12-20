import greet, { PI, counter, bump, Box, answer } from "./lib.js";
import * as U from "./util.js";
import { twice as dbl } from "./util.js";
console.log(greet("x"), PI, counter, bump(), counter, new Box(3).get(), answer);
console.log(U.twice(4), dbl(5), U.hi("y"), U.libns.PI, Object.keys(U).sort().join());
const res = await Promise.resolve("tla");
console.log(res, import.meta.url.length > 0);
export default class extends Box {}
