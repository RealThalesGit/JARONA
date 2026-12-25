function fromForIn(c, o) {
  while (true) {
    L2: try {
      for (const k in o) {
        break L2;
      }
    } finally {}
    if (c > 1) {
      log("more");
    }
    if (!(log(++c) < 3)) {
      break;
    }
  }
}
function fromFinally(c) {
  do {
    L1: try {} finally {
      try {
        throw c;
      } catch {
        if (log(c++) > 3) {
          break L1;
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
  while (true) {
    L1: {
      try {} finally {
        for (o.m of items()) {
          break L1;
        }
      }
      if (log(c) > 0) {
        continue;
      }
    }
    if (log(++c) > 4) {
      break;
    }
  }
}
function outerInFinally(c) {
  while (c-- > 0) {
    try {} finally {
      L1: while (true) {
        for (const v of items()) {
          break L1;
        }
      }
      continue;
    }
  }
}
let out = [];
const log = x => {
  out.push(x);
  return x;
};
for (const c of [0, 1, 2]) {
  out = [];
  fromForIn(c, { p: 1, q: 2 });
  fromFinally(c);
  fromForOf(c, {});
  outerInFinally(c);
  console.log(out.join(" "));
}
