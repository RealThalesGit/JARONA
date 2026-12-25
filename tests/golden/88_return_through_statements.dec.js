function L(x) {
  out.push(x);
  return x;
}
function* I() {
  try {
    yield 1;
    yield 2;
  } finally {
    L("I");
  }
}
async function* A() {
  try {
    yield 1;
    yield 2;
  } finally {
    L("A");
  }
}
async function a(c) {
  for (const i of I()) {
    try {
      while (true) {
        const w = await L(c++);
        if (w > 3) {
          return w;
        }
      }
    } catch (e) {}
  }
}
async function b(c) {
  for await (const i of A()) {
    try {
      while (true) {
        const w = await L(c++);
        if (w > 3) {
          return w;
        }
      }
    } catch (e) {}
  }
}
function d(c) {
  for (const i of I()) {
    try {
      while (true) {
        const w = L(c++);
        if (w > 3) {
          return w;
        }
      }
    } finally {
      L("f");
    }
  }
}
async function e(c) {
  for await (const i of A()) {
    for (const j of I()) {
      while (true) {
        const w = await L(c++);
        if (w > 3) {
          return [w];
        }
      }
    }
  }
}
function f(c) {
  try {
    try {
      while (true) {
        const w = L(c++);
        if (w > 3) {
          return [w];
        }
      }
    } catch (e) {
      L(e);
    }
  } catch (e) {
    L(1);
  }
}
async function* g(c) {
  for await (const i of A()) {
    try {
      while (true) {
        const w = yield L(c++);
        if (c > 3) {
          return c + w;
        }
      }
    } catch (e) {}
  }
}
var out = [];
(async () => {
  for (const h of [a, b, d, e, f]) {
    console.log(h.name, JSON.stringify(await h(1)), out.join());
    out = [];
  }
  const q = g(1);
  let r;
  do {
    r = await q.next(5);
    L(r.value);
  } while (!r.done);
  console.log(out.join());
})();
