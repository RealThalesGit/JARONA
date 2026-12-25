// Endless loops with others in them, left by the jumps of the inner ones.
let fs = [];
let out = [];
const log = (x) => {
  if (out.push(x) > 20) {
    throw "long";
  }
  return x;
};
function innerContinues(n) {
  l: for (;;) {
    if (++n > 3) {
      break;
    }
    for (let i = 0; ; i++) {
      fs.push(() => i);
      if (log(n)) {
        continue l;
      }
    }
  }
}
// (the body goes on after the jump back)
function usesOwnVariable(o, t) {
  for (let i = 0, j = 5; ; i++, j--) {
    while (true) {
      let { x = 1 } = o;
      if ((() => i)() < (o.v += x)) {
        try {
          t += x;
          if (t > 9) {
            return t;
          }
        } finally {
        }
        break;
      }
    }
  }
}
function loopStartsBlock(c) {
  for (;;) {
    l: do {
      let i = c;
      fs.push(() => i);
      for (let j = 0; j < 3; j++) {
        fs.push(() => j);
        if (log(--c) < 2) {
          continue l;
        }
      }
      if (c < 1) {
        return 1;
      }
    } while (log(c) > 0);
  }
}
// a round that ends in `continue` keeps its binding in QuickJS
function continueLast(c) {
  l: switch (c) {
    case 1:
    case 2:
      for (let i = 0; i < 3; i++) {
        fs.push(() => i);
        if (c < 2) {
        } else {
          break l;
        }
        continue;
      }
  }
}
function* breakBlock(c) {
  l: if (c > 1) {
    log("c");
  } else {
    for (let i = 0; ; i++) {
      fs.push(() => i);
      if (c < 2) {
      } else {
        break l;
      }
      if (log(i) > 1) {
        break;
      }
    }
    return;
  }
}
const kept = () => fs.map((f) => f()).join(" ");
for (const c of [0, 1, 2, 3]) {
  fs = [];
  out = [];
  innerContinues(c);
  const r = usesOwnVariable({ v: c }, c);
  continueLast(c);
  breakBlock(c).next();
  try {
    loopStartsBlock(c);
  } catch (e) {
    console.log(e);
  }
  console.log(r, "|", out.join(" "), "|", kept());
}
