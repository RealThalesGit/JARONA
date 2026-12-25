// What follows a statement that is left by `break` runs after its `finally`,
// or after the iterator is closed.
let out = [];
const log = (x) => (out.push(x), x);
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
    },
  };
}
function fromCatch(c) {
  out: try {
    throw c;
  } catch (e) {
    for (const v of values(3)) {
      if (c > 1) {
        break out;
      }
      c++;
    }
  }
  log("end");
}
// a `finally` that is always left by a jump
function jumpInFinally(c) {
  out: try {
    log("a");
  } finally {
    try {
      log("b");
    } finally {
      break out;
    }
    let f = () => f;
    log(f);
  }
  log("after");
}
// ... or by a `return` that is the end of the function
function returnInFinally(c) {
  try {
  } finally {
    log(c);
    return;
  }
}
function* throwInFinally() {
  try {
    try {
    } finally {
      l: try {
        throw 3;
      } finally {
        break l;
      }
    }
  } finally {
    log("outer");
  }
}
for (const c of [0, 1, 2]) {
  out = [];
  fromCatch(c);
  jumpInFinally(c);
  returnInFinally(c);
  throwInFinally().next();
  console.log(out.join(" "));
}
