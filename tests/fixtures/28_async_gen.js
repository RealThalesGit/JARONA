/* async generators, for await, yield* and generator return values */
function* inner() { yield 1; yield 2; return 3; }
function* outer() { const r = yield* inner(); yield r; }
console.log([...outer()].join(","));
async function* agen() { yield "a"; await null; yield "b"; }
(async () => {
  const got = [];
  for await (const v of agen()) got.push(v);
  console.log(got.join(""));
})();
function* counter() { let i = 0; while (true) { const cmd = yield i++; if (cmd === "stop") return; } }
const it = counter();
console.log(it.next().value, it.next().value, it.next("stop").done);
