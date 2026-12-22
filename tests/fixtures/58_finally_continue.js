// jumps out of `finally`, and `switch` inside `try` and `do ... while`
const log = [];
const f = (...a) => (log.push(a.join()), a[0]);

function leaveThroughFinally(o) {
  L: for (let i = 0; ; i++) {
    try {
      switch (f(i)) {
        case 9: {
          return "nine";
        }
      }
      let g = 0;
      for (;;) {
        if (++g > 3) {
          f("g");
          break;
        }
        if (f(g) < o.x - i) break L;
      }
    } finally {
      if (o.y > i) {
        f("again", i);
        continue L;
      }
    }
  }
  return f("end");
}
log.push(leaveThroughFinally({ x: 0, y: 3 }) ?? "none");
log.push(leaveThroughFinally({ x: 9, y: 3 }));

function returnFromLoops(list) {
  for (const x of list) {
    try {
      // (a `return` out of a loop inside `switch` breaks QuickJS 2023's qjsc)
      if (x === 2) {
        for (const y of list) {
          if (y === 3) return f("found", x, y);
        }
      }
    } finally {
      if (x === 1) continue;
      f("after", x);
    }
  }
  return "nothing";
}
log.push(returnFromLoops([1, 2, 3]), returnFromLoops([1, 2]), returnFromLoops([]));

function doSwitch(o, n) {
  M: for (let i = 0; ; i++) {
    if (i > 2) break;
    let g = 0;
    do {
      if (++g > 4) break;
      const v = f(g * n);
      switch (v) {
        case 2: {
          continue;
        }
      }
      if (f(v) === 6) break M;
    } while (o.y && o.z > g);
  }
  return "done";
}
log.push(doSwitch({ y: 1, z: 3 }, 1), doSwitch({ y: 1, z: 9 }, 2), doSwitch({ y: 0 }, 2));

function constAtTheEnd(o, c) {
  while (c !== 1) {
    let [x, v] = o;
    if (f(x) != v++) {
      const t = {
        a: v,
        f() {
          return super.toString === {}.toString && this.a;
        }
      };
      f(t.f());
      return "left";
    }
    c--;
    o = [v, c];
  }
}
log.push(constAtTheEnd([1, 2], 3), constAtTheEnd([2, 2], 2), constAtTheEnd([1, 1], 5));

// the value of the round is no operand of the body's expressions
function forOfCommas(list, a) {
  for (const x of list) {
    let l = (a += (list.indexOf(--a), list.length));
    a = a - (a++, x);
    f(l, a);
  }
  try {
    f("try");
  } finally {
    for (const x in list) a += (f(--a), +x);
  }
  return a;
}
log.push(forOfCommas([5, 6], 1));

function returnAssigned(o, a) {
  while (true) {
    let { y } = o;
    if (o.x) {
      return (a ??= (y++, y));
    }
    o = { x: 1, y: y + 1 };
  }
}
log.push(returnAssigned({ y: 1 }), returnAssigned({ y: 1 }, 7));

function returnAfterPattern(o, a) {
  for (let i = 0; ; i++) {
    let l = a[i];
    if (f(l) > 1) {
      [o.x, l] = a;
      return undefined;
    }
  }
}
const box = {};
returnAfterPattern(box, [1, 2, 3]);
log.push(box.x);

// not an `else`: the inner test goes on to the code after the block
function skipSome(list, a, c) {
  const out = [];
  for (const x of list) {
    if (a) {
      try {
        out.push(() => x);
      } catch {}
      if (f({ ...list, x }.x) < 6) {
        if (c && c > x) continue;
      }
    }
    if (!list.none) return [f("ret", x), out.map(g => g())].join();
  }
  return out.map(g => g()).join();
}
log.push(skipSome([1, 2, 3], 1, 3), skipSome([1, 2], 1, 9), skipSome([4], 0, 1));

console.log(log.join("|"));
