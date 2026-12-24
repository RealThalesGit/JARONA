function L(x) {
  out.push(typeof x === "function" ? x() : x);
  return x;
}
function switchInLoop(c) {
  L1: {
    switch (c | 0) {
      case 0:
      default:
        if (c > 1) {
          break L1;
        }
    }
    L("x");
  }
  if (--c) {
    a = L(c);
  }
}
function switchInBlock(c) {
  L1: {
    switch (c) {
      case 1:
        L("1");
      case 3:
        if (a) {
          break L1;
        }
        L("m");
    }
    L("x");
  }
  L("end");
}
function tryInLoop(c) {
  L1: {
    try {
      if (c) {
        break L1;
      }
      L("t");
    } finally {
      L("f");
    }
    let k = c + 1;
    L(() => k);
  }
  L("end");
}
function tryLast(c) {
  try {
    L1: {
      if (--c) {
        if (a || L(c)) {
          break L1;
        }
        L("y");
      }
      try {} finally {
        L("f");
      }
    }
  } catch (e) {}
  L("end");
}
function functionInElse(c) {
  do {
    L(c);
    if (c > 1) {
      if (c && a) {
        continue;
      }
    } else {
      function f() {
        return "f";
      }
    }
    L(typeof f);
  } while (L(--c) > 0);
}
function constantArm(c) {
  out.push(c >> 1 ? L("A") : --c);
  try {} catch (e) {}
}
function outOfFinally(c) {
  for (const v of [1, 2]) {
    try {
      if (c > v) {
        break;
      }
      L("t");
    } finally {
      L("f");
    }
    let k = v;
    L(() => k);
  }
  L("end");
}
function assignedAndChanged(c) {
  a = 2;
  c -= a;
  L(c-- ? "x" : a--);
  L(c++ + (c -= L(2), --c));
  c = L(5);
  L([c, c++, c]);
}
var log = typeof console === "undefined" ? print : console.log;
var a = 1;
var out = [];
for (const f of [switchInLoop, switchInBlock, tryInLoop, tryLast, functionInElse, constantArm, outOfFinally]) {
  for (const c of [0, 1, 2, 3]) {
    out = [];
    a = 1;
    f(c);
    log(c, out.join(), a);
  }
}
for (const c of [0, 1, 2, 3]) {
  out = [];
  a = 1;
  assignedAndChanged(c);
  log(c, out.join(), a);
}
