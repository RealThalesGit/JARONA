// Asynchronous generators: `return undefined` waits and `return` does not,
// and a `return` of `yield*` or out of `for of`.
const out = [];
async function* bare(c) {
  if (c) {
    return;
  }
  yield 1;
}
async function* undef(c) {
  if (c) {
    return undefined;
  }
  yield 1;
}
async function* inner(k) {
  yield k;
  return k + 1;
}
async function* delegated(k) {
  return yield* inner(k);
}
async function* fromForOf(list) {
  for (const x of list) {
    if (x > 1) {
      return x;
    }
    yield x;
  }
}
async function* fromForAwait(list) {
  for await (const x of list) {
    if (x > 1) {
      return x;
    }
    yield x;
  }
}
async function all(name, g) {
  let r;
  do {
    r = await g.next();
    out.push(name + r.value);
  } while (!r.done);
}
(async () => {
  const order = [];
  await Promise.all([undef(1).next().then(() => order.push("undef")), bare(1).next().then(() => order.push("bare"))]);
  console.log(order.join());
  await all("d", delegated(4));
  await all("o", fromForOf([1, 2, 3]));
  await all("a", fromForAwait([1, 2, 3]));
  console.log(out.join(" "));
})();
