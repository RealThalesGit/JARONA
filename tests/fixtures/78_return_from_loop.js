// A loop without a condition whose only way out is `return value`, inside
// `try ... finally` or `for ... of`: the value stays on the stack while the
// catch offset below it is removed.
function fromFinally(io) {
  try {
    while (true) {
      const c = io.read();
      if (c) {
        return c;
      }
    }
  } finally {
    io.close();
  }
}
function fromForOf(io, list) {
  for (const x of list) {
    while (true) {
      const c = io.read(x);
      if (c) {
        return c;
      }
    }
  }
  return null;
}
async function fromAsync(io) {
  try {
    while (true) {
      const c = await io.read();
      const r = c === 1 ? null : c;
      if (r) {
        if (r.ok) {
          io.rest = r.rest;
        }
        return r;
      }
    }
  } catch {
    return "failed";
  } finally {
    await io.close();
  }
}
function source(values) {
  let k = 0;
  return { read: () => values[k++], close: () => console.log("closed") };
}
console.log(fromFinally(source([0, 0, 7])));
console.log(fromForOf(source([0, 5]), ["a"]), fromForOf(source([]), []));
const io = source([0, 1, { ok: true, rest: "left" }]);
fromAsync(io).then((r) => console.log(JSON.stringify(r), io.rest));
