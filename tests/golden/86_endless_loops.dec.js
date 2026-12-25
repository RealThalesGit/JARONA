function innerContinues(n) {
  while (true) {
    if (++n > 3) {
      break;
    }
    for (let i = 0;; i++) {
      fs.push(() => i);
      if (log(n)) {
        break;
      }
    }
  }
}
function usesOwnVariable(o, t) {
  for (let i = 0, j = 5;; i++, j--) {
    while (true) {
      let { x = 1 } = o;
      if ((() => i)() < (o.v += x)) {
        try {
          t += x;
          if (t > 9) {
            return t;
          }
        } finally {}
        break;
      }
    }
  }
}
function loopStartsBlock(c) {
  while (true) {
    let i = c;
    fs.push(() => i);
    L1: {
      for (let j = 0; j < 3; j++) {
        fs.push(() => j);
        if (log(--c) < 2) {
          break L1;
        }
      }
      if (c < 1) {
        return 1;
      }
    }
    if (log(c) > 0) {
      continue;
    }
  }
}
function continueLast(c) {
  switch (c) {
    case 1:
    case 2:
      let i = 0;
      for (; i < 3; i++) {
        fs.push(() => i);
        if (!(c < 2)) {
          return;
        }
      }
  }
}
function* breakBlock(c) {
  if (c > 1) {
    log("c");
  } else {
    for (let i = 0;; i++) {
      fs.push(() => i);
      if (!(c < 2)) {
        break;
      }
      if (log(i) > 1) {
        return;
      }
    }
  }
}
let fs = [];
let out = [];
const log = x => {
  if (out.push(x) > 20) {
    throw "long";
  }
  return x;
};
const kept = () => fs.map(f => f()).join(" ");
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
