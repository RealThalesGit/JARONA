function inFinally(c) {
  try {
    L1: try {
      log("a");
    } finally {
      try {
        if (c < 2) {
          log("b");
        } else {
          break L1;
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
  while (true) {
    switch (log(c)) {
      case 1:
        if (a) {
          break;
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
    L1: {
      try {
        log("t");
      } finally {
        if (c > 2) {
          break L1;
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
      switch (c) {
        case 2:
          if (log(a)) {
            break;
          }
      }
      let k = c++;
      log(k);
  }
}
function inDefault(c) {
  switch (c) {
    default:
      L1: try {
        try {
          throw {};
        } catch {
          if (c > 1) {
            break L1;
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
let out = [];
const log = x => {
  out.push(x);
  return x;
};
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
