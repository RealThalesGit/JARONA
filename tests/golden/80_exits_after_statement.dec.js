function values(n) {
  let i = 0;
  return {
    [Symbol.iterator]() {
      return this;
    },
    next: () => ({ done: i >= n, value: i++ }),
    return() {
      log("closed");
      return {};
    }
  };
}
function fromCatch(c) {
  L1: try {
    throw c;
  } catch (e) {
    for (const v of values(3)) {
      if (c > 1) {
        break L1;
      }
      c++;
    }
  }
  log("end");
}
function jumpInFinally(c) {
  L1: try {
    log("a");
  } finally {
    try {
      log("b");
    } finally {
      break L1;
    }
    let f = () => f;
    log(f);
  }
  log("after");
}
function returnInFinally(c) {
  L1: try {} finally {
    log(c);
    break L1;
  }
}
function* throwInFinally() {
  try {
    try {} finally {
      L1: try {
        throw 3;
      } finally {
        break L1;
      }
    }
  } finally {
    log("outer");
  }
}
let out = [];
const log = x => {
  out.push(x);
  return x;
};
for (const c of [0, 1, 2]) {
  out = [];
  fromCatch(c);
  jumpInFinally(c);
  returnInFinally(c);
  throwInFinally().next();
  console.log(out.join(" "));
}
