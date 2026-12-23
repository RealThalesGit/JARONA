function shortCircuits(a, b, o) {
  if (a) {
    f("and", b);
  }
  if (!a) {
    f("or", b);
  }
  a ?? f("nullish", b);
  if (!a) {
    f("not", b);
  }
  if (a && b) {
    f("both");
  }
  if (a && !b) {
    f("mixed");
  }
  if (a || b) {
    f("x");
    f("y");
  }
  if (a) {
    f("yes");
  } else {
    f("no");
  }
  if (a) {
    f("only");
  }
  if (!a) {
    f("unless");
  }
  if (a) {
    if (b) {
      f("ab");
    } else {
      f("a");
    }
  } else if (b) {
    f("b");
  } else {
    f("none");
  }
  if (f(a)) {
    f(b);
  }
  if (o) {
    o.n = 1;
    o.m ||= 2;
  }
  if (o) {
    delete o.n;
  }
  if (a) {
    b;
  }
  return a && f("value");
}
function dangling(a, b) {
  if (a) {
    if (b) {
      f("in");
    }
  } else {
    f("else");
  }
  if (a) {
    if (b) {
      f("t");
    } else {
      f("e");
    }
    return;
  }
  f("outer");
}
function assignedInit(list) {
  var s = 0;
  var k = "a";
  for (var i = 0; i < list.length; i++) {
    s += list[i];
  }
  i = 0;
  var n = list.length;
  for (; i < n; i++) {
    s += list[i] * n;
  }
  for (i = list.length - 1; i >= 0; i--) {
    if (list[i] != 2) {
      s += i;
    }
  }
  s += i;
  for ((i = "x" in list ? 5 : 1); i < 3; i++) {
    s += i;
  }
  for ((i = k in { a: 1 }); i < 4; i++) {
    s += +i;
  }
  for (i = 0; i < 3; i++) {
    for (n = 0; n < 3; n++) {
      if (n > i) {
        break;
      }
      s += n;
    }
  }
  i = 7;
  for (; n < 5; n++) {
    s += i;
  }
  return [s, i, n].join();
}
function varInit(a) {
  var fs = [];
  for (var i = 0, n = a.length; i < n; i++) {
    fs.push(() => i);
  }
  for (var j = 9; j > 7; j--) {
    fs.push(() => j);
  }
  return fs.map(g => g()).join() + i + j;
}
function* yields(a) {
  if (a) {
    yield 1;
  }
  if (a) {
    yield 2;
  } else {
    yield 3;
  }
  for (var i = yield 4; i < 3; i++) {
    yield i;
  }
}
async function awaits(a) {
  if (a) {
    await f("await");
  }
  if (a) {
    await f("t");
  } else {
    await f("e");
  }
}
function constantTests(x) {
  var kept;
  while (true) {
    {
      let y = x;
      f("live", y);
    }
    f("other");
    if (false) {
      f(function() {
        return "shown";
      });
    }
    kept = typeof kept;
    if (x-- < 1) {
      break;
    }
  }
  return kept;
}
function catches(a) {
  try {
    if (a) {
      a.b.c();
    }
  } catch (e) {
    if (a > 1) {
      f("big");
    } else {
      f(e.name);
    }
  } finally {
    if (a) {
      f("fin");
    }
  }
}
function nullishLoops(c) {
  let _t1, _t2, _t3, _t4, _t5;
  while (true) {
    _t1 = next(1);
    if (_t1 == null) {
      continue;
    }
    if (!_t1) {
      break;
    }
  }
  while (true) {
    _t2 = c ? next(2) : c;
    if (_t2 == null) {
      continue;
    }
    if (!_t2) {
      break;
    }
  }
  while (true) {
    f("body");
    _t3 = c && next(3);
    if (_t3 == null) {
      continue;
    }
    if (!_t3) {
      break;
    }
  }
  while (true) {
    _t5 = next(1);
    if (_t5 == null) {
      if (c) {
        continue;
      }
      _t4 = 7;
    } else {
      _t4 = _t5;
    }
    if (!_t4) {
      break;
    }
  }
  if (next(null) ?? false) {
    f("no");
  } else {
    f("null");
  }
  if (next(3) ?? false) {
    f("yes");
  }
  if (next(4) ?? null) {
    f("yes");
  } else {
    f("null");
  }
  if (next(5) || false) {
    f("or");
  }
  if (!(next(5) ?? true)) {
    f("no");
  }
  if (next(5)?.toFixed(1)) {
    f("chain");
  }
  while (true) {
    if (!(next(1) ?? false)) {
      break;
    }
    f("while");
  }
  do {
    f("do");
  } while (next(1) ?? false);
  return next(6) ?? (c && next(7));
}
const log = [];
const f = (...a) => {
  log.push(a.join());
  return a[0];
};
for (const a of [0, 1, null]) {
  for (const b of [0, 2]) {
    log.push(shortCircuits(a, b, a && {}));
  }
}
dangling(0, 1);
dangling(1, 0);
dangling(1, 1);
log.push(assignedInit([1, 2, 3]));
log.push(varInit([1, 2]));
for (const a$1 of [0, 1]) {
  const g = yields(a$1);
  let r = g.next();
  while (!r.done) {
    log.push(r.value);
    r = g.next(1);
  }
}
log.push(constantTests(1));
catches(0);
catches(1);
catches(2);
let calls = 0;
const next = x => {
  if (++calls % 4) {
    return x;
  }
  return 0;
};
nullishLoops(1);
log.push(calls);
awaits(0).then(() => awaits(1)).then(() => console.log(log.join("|")));
