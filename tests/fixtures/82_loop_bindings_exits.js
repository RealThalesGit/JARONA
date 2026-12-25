// Loops whose variables are kept by functions, left from inside.
let fs = [];
let out = [];
const log = (x) => (out.push(x), x);
function breakInTry(c) {
  l: try {
    for (let i = 0; i < 3; i++) {
      fs.push(() => i);
      if (c++ == 1) {
        break l;
      }
    }
  } finally {
    log("f");
  }
  return c;
}
// (the `continue` of the outer loop skips the new binding of QuickJS)
function continueOuter(c) {
  l: for (let i = 0; i < 3; i++) {
    fs.push(() => i);
    while (true) {
      if (log(c++) > 2) {
        continue l;
      } else {
        log("e");
      }
      if (log(c++) > 3) {
        break;
      }
    }
    if (log(++c) > 4) {
      return log("z");
    }
  }
}
function loopInLoop(c) {
  for (let v of [5, 6, 7]) {
    fs.push(() => v);
    l: {
      for (let i = 0; i < 3; i++) {
        fs.push(() => i);
        if (c > 1) {
          break l;
        }
      }
      log("all");
    }
  }
}
function continueInCatch(c) {
  while (c-- > 0) {
    try {
      throw { m: c };
    } catch ({ m }) {
      fs.push(() => m);
      try {
        continue;
      } catch {
      }
      log("never");
    }
  }
}
// every round ends in `continue`
async function* onlyContinue(c) {
  try {
    l: for (let i = 0; i < 3; i++) {
      fs.push(() => i);
      try {
        if (c > 1) {
          continue l;
        }
        return;
      } finally {
        log("g");
      }
    }
  } finally {
  }
}
for (const c of [0, 1, 2, 3]) {
  fs = [];
  out = [];
  breakInTry(c);
  continueOuter(c);
  loopInLoop(c);
  continueInCatch(c);
  onlyContinue(c).next();
  console.log(out.join(" "), "|", fs.map((f) => f()).join(" "));
}
