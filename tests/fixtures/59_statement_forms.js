// conditions written as expressions, `for` initialisers, constant tests, values tested twice
const log = [];
const f = (...a) => (log.push(a.join()), a[0]);

function shortCircuits(a, b, o) {
  a && f("and", b);
  a || f("or", b);
  a ?? f("nullish", b);
  !a && f("not", b);
  a && b && f("both");
  a && (b || f("mixed"));
  (a || b) && (f("x"), f("y"));
  a ? f("yes") : f("no");
  a ? f("only") : 0;
  a ? 0 : f("unless");
  a ? (b ? f("ab") : f("a")) : b ? f("b") : f("none");
  !(f(a) && f(b));
  o && (o.n = 1, o.m ||= 2);
  o && delete o.n;
  a && b;
  return a && f("value");
}
for (const a of [0, 1, null]) for (const b of [0, 2]) log.push(shortCircuits(a, b, a && {}));

function dangling(a, b) {
  if (a) {
    b && f("in");
  } else {
    f("else");
  }
  if (a) b ? f("t") : f("e");
  else f("outer");
}
dangling(0, 1), dangling(1, 0), dangling(1, 1);

function assignedInit(list) {
  var i, n, s = 0, k = "a";
  for (i = 0; i < list.length; i++) s += list[i];
  for (i = 0, n = list.length; i < n; i++) s += list[i] * n;
  for (i = list.length - 1; i >= 0; i--) { if (list[i] == 2) continue; s += i; }
  s += i;
  for (i = ("x" in list) ? 5 : 1; i < 3; i++) s += i;
  for (i = (k in { a: 1 }); i < 4; i++) s += +i;
  outer: for (i = 0; i < 3; i++) for (n = 0; n < 3; n++) { if (n > i) continue outer; s += n; }
  i = 7;
  for (; n < 5; n++) s += i;
  return [s, i, n].join();
}
log.push(assignedInit([1, 2, 3]));

function varInit(a) {
  var fs = [];
  for (var i = 0, n = a.length; i < n; i++) fs.push(() => i);
  for (var j = 9; j > 7; j--) fs.push(() => j);
  return fs.map((g) => g()).join() + i + j;
}
log.push(varInit([1, 2]));

function* yields(a) {
  var i;
  a && (yield 1);
  a ? yield 2 : yield 3;
  for (i = yield 4; i < 3; i++) yield i;
}
for (const a of [0, 1]) {
  const g = yields(a);
  for (let r = g.next(); !r.done; r = g.next(1)) log.push(r.value);
}

async function awaits(a) {
  a && (await f("await"));
  a ? await f("t") : await f("e");
}

function constantTests(x) {
  while (true) {
    if (![]) return "dead";
    if (![]) { var kept = 1; f(kept); }
    if (!![]) { let y = x; f("live", y); } else f("dead");
    if (![]) f("dead"); else f("other");
    if (![]) { f(function () { return "shown"; }); }
    kept = typeof kept;
    if (x-- < 1) break;
  }
  return kept;
}
log.push(constantTests(1));

function catches(a) {
  try { a && a.b.c(); } catch (e) { a > 1 ? f("big") : f(e.name); } finally { a && f("fin"); }
}
catches(0), catches(1), catches(2);

// a value tested for null and then for truth is computed once
let calls = 0;
const next = (x) => ++calls % 4 ? x : 0;
function nullishLoops(c) {
  do {} while (next(1) ?? (7 || c));
  do {} while ((c ? next(2) : c) ?? (7 || c));
  do { f("body"); } while ((c && next(3)) ?? (7 || c));
  do {} while (next(1) ?? (c || 7));
  if (next(null) ?? false) f("no"); else f("null");
  if (next(3) ?? false) f("yes");
  if (next(4) ?? null) f("yes"); else f("null");
  if (next(5) || false) f("or");
  if (!(next(5) ?? true)) f("no");
  if (next(5)?.toFixed(1)) f("chain");
  while (next(1) ?? false) f("while");
  do { f("do"); } while (next(1) ?? false);
  return next(6) ?? (c && next(7));
}
nullishLoops(1);
log.push(calls);

awaits(0).then(() => awaits(1)).then(() => console.log(log.join("|")));
