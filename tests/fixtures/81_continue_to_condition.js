// A `continue` runs the condition of `do ... while`, also from a loop or
// `finally` inside, and one of an outer loop is not one of the inner loop.
let out = [];
const log = (x) => (out.push(x), x);
function fromForIn(c, o) {
  do {
    l: try {
      for (const k in o) {
        break l;
      }
    } finally {
    }
    if (c > 1) {
      log("more");
    }
  } while (log(++c) < 3);
}
function fromFinally(c) {
  do {
    l: try {
    } finally {
      try {
        throw c;
      } catch {
        if (log(c++) > 3) {
          break l;
        }
      } finally {
        log("f");
      }
    }
    let k = c++;
  } while (log(--c) < 6);
}
function* items() {
  try {
    yield 1;
    yield 2;
  } finally {
    log("closed");
  }
}
function fromForOf(c, o) {
  for (;;) {
    l: do {
      try {
      } finally {
        for (o.m of items()) {
          break l;
        }
      }
    } while (log(c) > 0);
    if (log(++c) > 4) {
      return;
    }
  }
}
function outerInFinally(c) {
  l: while (c-- > 0) {
    try {
    } finally {
      while (true) {
        for (const v of items()) {
          continue l;
        }
      }
    }
  }
}
for (const c of [0, 1, 2]) {
  out = [];
  fromForIn(c, { p: 1, q: 2 });
  fromFinally(c);
  fromForOf(c, {});
  outerInFinally(c);
  console.log(out.join(" "));
}
