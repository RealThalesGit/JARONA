function* inner() {
  yield 1;
  yield 2;
  return 3;
}
function* outer() {
  const r = yield* inner();
  yield r;
}
async function* agen() {
  yield "a";
  await null;
  yield "b";
}
function* counter() {
  let i = 0;
  while (true) {
    const cmd = yield i++;
    if (cmd === "stop") {
      break;
    }
  }
}
console.log([...outer()].join(","));
(async () => {
  const got = [];
  for await (const v of agen()) {
    got.push(v);
  }
  console.log(got.join(""));
})();
const it = counter();
console.log(it.next().value, it.next().value, it.next("stop").done);
