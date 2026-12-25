function breakInTry(c) {
  L1: try {
    for (let i = 0; i < 3; i++) {
      fs.push(() => i);
      if (c++ == 1) {
        break L1;
      }
    }
  } finally {
    log("f");
  }
  return c;
}
function continueOuter(c) {
  L1: for (let i = 0; i < 3; i++) {
    fs.push(() => i);
    while (true) {
      if (log(c++) > 2) {
        continue L1;
      }
      log("e");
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
  L1: for (let v of [5, 6, 7]) {
    fs.push(() => v);
    for (let i = 0; i < 3; i++) {
      fs.push(() => i);
      if (c > 1) {
        continue L1;
      }
    }
    log("all");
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
      } catch {}
      log("never");
    }
  }
}
async function* onlyContinue(c) {
  try {
    let i = 0;
    for (; i < 3; i++) {
      fs.push(() => i);
      try {
        if (!(c > 1)) {
          return;
        }
      } finally {
        log("g");
      }
    }
  } finally {}
}
let fs = [];
let out = [];
const log = x => {
  out.push(x);
  return x;
};
for (const c of [0, 1, 2, 3]) {
  fs = [];
  out = [];
  breakInTry(c);
  continueOuter(c);
  loopInLoop(c);
  continueInCatch(c);
  onlyContinue(c).next();
  console.log(out.join(" "), "|", fs.map(f => f()).join(" "));
}
