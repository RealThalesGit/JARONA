// effects in the middle of an expression, and loops with odd exits
const log = [];
const f = (...a) => (log.push(a.join()), a.length);
const box = { x: 1, y: 4 };
const list = [3, 4, 5];

function commas(list, a, b) {
  const r = f(a, (f(1), b), (f(2), f(3), list.length));
  b += (a = (list.includes(b), list.length));
  list[1] = (a = (list.includes(2), list.length));
  return [r, a, b + (++b, a), b + (b += 2, a), list.x + (f(4), a)].join();
}
function localCommas(n) {
  let c = n, d = 1;
  return [c - (c++, d), c - (--c, d), c - (c += 5, d), c - (d = c--, d), c, d].join();
}
log.push(localCommas(3), commas([3, 4, 5], 1, 2));

function tag(s, ...v) {
  return s.raw.join("_") + v.join();
}
log.push(tag`a${(f(5), 4)}b${(delete box.zz, "x" in box, 6)}`);
log.push(`${(list.concat(1), list.length)}-${(f(6), box.y)}`);
log.push({ a: (f(7), 1), b: [(f(8), 2), ...list, (f(9), 3)] }.b.join());

function* conditional(v, g, a) {
  g(1, ...a, v ? yield a : 2);
  g(1, v ? yield a : 2);
}
for (const v of [0, 1]) for (const x of conditional(v, f, list)) log.push(x.join());

function missing() {
  try {
    NotDefinedAnywhere;
    return 1;
  } catch (e) {
    return e.name;
  }
}
log.push(missing());

function emptyThen(v, w, a) {
  for (const i of a) {
    if (v && w) {
    } else {
      [v, w] = [w, v];
      f(v, w);
    }
    if (i == 4) break;
  }
}
emptyThen(1, 0, list);

function nestedContinue(a) {
  L0: for (let i = 0; i < 3; i++) {
    for (let j = 0; j < 1; j++) {
      switch (a) {
        case 3: {
          continue;
        }
        case 0: {
          break;
        }
        default:
          f("d");
      }
      f("after", i);
      continue L0;
    }
  }
}
[0, 1, 3].forEach(nestedContinue);

function foreverContinue(a, n) {
  L0: for (let i = 0; ; i++) {
    if (--n < 0) return i;
    for (let j = 0; j < 1; j++) {
      switch (a) {
        case 3: {
          continue;
        }
        case 0: {
          break;
        }
        default:
          f("d");
      }
      continue L0;
    }
  }
}
log.push([0, 1, 3].map(a => foreverContinue(a, 3)).join());

function breakUsesLocal(o, n) {
  for (let i = 0; ; i++) {
    if (i > 7) break;
    if (n) {
      for (;;) {
        let l = i > 3 ? o : i;
        if (o.y != l) {
          f(!o.x ? 5 : (l ||= 6));
          break;
        }
      }
      continue;
    }
  }
}
breakUsesLocal(box, 1);

function returnsLocal(n, next) {
  L: for (;;) {
    if (++n > 7) break;
    let l = next();
    if (l) {
      for (let i = 0; ; i++) {
        if (++n > 5) {
          f("g");
          break;
        }
        if (l != 3) continue L;
      }
      return l;
    }
  }
}
log.push(returnsLocal(0, () => 2), returnsLocal(0, () => 3));

function tryThenBreak(o, n) {
  for (let i = 0; ; i++) {
    if (++n > 7) break;
    if (i > 1) {
      try {
        switch (o.y - i) {
          case 2: {
            continue;
          }
        }
      } finally {
        f("fin", i);
      }
      break;
    }
  }
  f("end", n);
}
tryThenBreak(box, 0);

// `return` with a short circuit in one arm: the test runs once
let calls = 0;
const count = v => (calls++, v);
function arms(o, x) {
  return o ? count(x) && f("and") : f("else");
}
function nullishArm(o, x) {
  return o ? count(x) ?? f("nullish") : count(x) || f("or");
}
function longArm(o, x) {
  return o ? count(x) || count(1) && count(2) && (f("a"), f("b")) : x ? f("c") : count(0) && f("d");
}
for (const o of [0, 1]) for (const x of [0, 1, null]) log.push(arms(o, x), nullishArm(o, x), longArm(o, x), calls);

function switchThenReturn(o, n) {
  while (true) {
    if (++n > 7) {
      break;
    }
    if (o.y > n) {
      switch (n) {
        case 2: {
          continue;
        }
      }
      return null;
    }
  }
  if (n) f("end");
  return n;
}
log.push(switchThenReturn(box, 1), switchThenReturn(box, 2), switchThenReturn(box, 5));

function switchThenBreak(o, n) {
  while (true) {
    if (n++ % 2) {
      switch (n) {
        case 4: {
          continue;
        }
        default: {
          f("out", n);
        }
      }
      break;
    }
  }
}
switchThenBreak(box, 1);
switchThenBreak(box, 3);

function continueOuter(o) {
  L: for (const k in o) {
    let g = 0;
    do {
      if (++g > 3) break;
      try {
        switch (o.x) {
          case g: {
            continue;
          }
        }
      } catch (e) {}
      if (k == "y") continue L;
    } while (o.y);
    f(k, g);
  }
}
continueOuter(box);

function bareRead(o, n, z) {
  const c = f();
  let last;
  do {
    if (++n > 7) {
      f(1);
      break;
    }
    if (3 !== o.x) {
      f(3);
      if (!o.y) {
        return c;
      }
      c;
    }
  } while ((last = "s") !== z);
  return last;
}
log.push(bareRead(box, 5, "t"), bareRead({ x: 1 }, 5, "t"), bareRead({ x: 3 }, 0, "s"));

console.log(log.join("|"));
