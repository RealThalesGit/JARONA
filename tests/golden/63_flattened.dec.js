function withLet(log, a) {
  log.push("start");
  if (a) {
    log.push("yes");
  } else {
    log.push("no");
  }
  log.push("end");
  return log;
}
function guarded(log) {
  log.push(1);
  try {
    log.push(2);
    if (log.length > 1) {
      throw new Error("x");
    }
  } catch (e) {
    log.push(e.message);
  } finally {
    log.push(3);
  }
  return log;
}
function nested(log) {
  log.push("first");
  log.push("a");
  log.push("b");
  log.push("last");
  return log;
}
function items(log, a) {
  for (let i = 0; i < a; i++) {
    log.push("two");
    if (!i) {
      log.push("zero");
    }
    log.push("one");
  }
  return log;
}
function machine(input) {
  let state = 100001;
  const seen = [];
  for (const c of input) {
    switch (state) {
      case 100001:
        state = c === "a" ? 100002 : 100001;
        break;
      case 100002:
        state = c === "b" ? 100003 : 100001;
        break;
      case 100003:
        state = 100001;
    }
    seen.push(state - 100000);
  }
  return seen;
}
function shared(log) {
  let state = 811111;
  const show = () => log.push(state);
  while (state !== 733333) {
    switch (state) {
      case 811111:
        show();
        state = 722222;
        break;
      case 722222:
        show();
        state = 733333;
    }
  }
  return log;
}
function inTry(a) {
  const got = [];
  got.push("first");
  try {
    const f = () => a + 1;
    got.push(f());
  } finally {
    got.push("f");
  }
  got.push("end");
  return got.join();
}
function branches(a) {
  const got = [];
  if (a) {
    try {
      got.push(a.x.y);
    } catch (e) {
      got.push(e.name);
    } finally {
      got.push("f");
    }
  } else {
    got.push("no");
  }
  got.push("end");
  return got.join();
}
function two(a) {
  a++;
  return a;
}
function leaves(a, c) {
  const out = [];
  L1: while (out.length < 9) {
    try {
      try {
        for (; c; c--) {
          if (a) {
            break L1;
          }
        }
        if (c == 5) {
          throw 1;
        }
      } finally {
        out.push("f");
      }
    } catch (e) {
      out.push("c");
    }
  }
  out.push("five");
  out.push("six");
  return out.join();
}
print(withLet([], 1).join(), withLet([], 0).join());
print(guarded([]).join());
print(nested([]).join());
print(items([], 2).join());
print(machine("aabxab").join(), shared([]).join());
console.log(inTry(1), branches(0), branches({}), branches({ x: { y: 2 } }), two(1));
console.log(leaves(1, 1), leaves(0, 1));
