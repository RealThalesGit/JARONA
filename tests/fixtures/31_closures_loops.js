/* closures capturing loop variables, IIFEs and hoisting */
const fns = [];
for (let i = 0; i < 3; i++) fns.push(() => i);
console.log(fns.map(f => f()).join(","));
var acc = [];
for (var j = 0; j < 3; j++) acc.push(j);
console.log(acc.join(","), j);
const counter = (function () {
  let c = 0;
  return { inc: () => ++c, get: () => c };
})();
counter.inc(); counter.inc();
console.log(counter.get());
console.log(hoisted());
function hoisted() { return "hoisted"; }
for (const key in { a: 1, b: 2 }) console.log("key", key);
