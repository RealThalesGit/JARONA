// Labeled statements that have to be found again: at the start of a loop, in
// an arm of an `if`, in a `case`, around a `try` and inside a `finally`.
let out = [];
const log = (x) => (out.push(x), x);
function inFinally(c) {
  try {
    l: try {
      log("a");
    } finally {
      try {
        if (c < 2) {
          log("b");
        } else {
          break l;
        }
      } finally {
        log("g");
      }
      return log(9);
    }
  } finally {
    log("f");
  }
}
function atLoopStart(c, a) {
  for (;;) {
    l: switch (log(c)) {
      case 1:
        if (a) {
          break l;
        }
        log(4);
    }
    if (++c > 3) {
      break;
    }
    log(5);
  }
}
function inArm(c) {
  if (c > 1) {
    l: {
      try {
        log("t");
      } finally {
        if (c > 2) {
          break l;
        }
      }
      log(1);
    }
    log("arm");
  }
}
function inCase(c, a) {
  switch (c) {
    case 1:
    case 2:
      l: switch (c) {
        case 2:
          if (log(a)) {
            break l;
          }
          c;
      }
      let k = c++;
      log(k);
  }
}
function inDefault(c) {
  switch (c) {
    default:
      l: try {
        try {
          throw {};
        } catch {
          if (c > 1) {
            break l;
          }
          log(4);
        }
      } finally {
        log("d");
      }
    case 1:
      log(5);
  }
}
for (const c of [0, 1, 2, 3]) {
  for (const a of [0, 1]) {
    out = [];
    inFinally(c);
    atLoopStart(c, a);
    inArm(c);
    inCase(c, a);
    inDefault(c);
    console.log(out.join(" "));
  }
}
