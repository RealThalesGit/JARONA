var ns;
function L(x) {
  log.push(x);
  return x;
}
function K() {
  log.push("K");
  return "k";
}
function O() {
  log.push("O");
  return box;
}
function same(c) {
  return L(c) === c || (c ? L(1) : L(2));
}
function other(c) {
  return L(c) !== c && O().f(3);
}
function keyed(c) {
  return box[K()] && (box[K()] = c);
}
function update(c) {
  if (c) {
    throw box[K()]++;
  }
  O().k += c;
}
function pattern() {
  return () => ({ k: box.z } = O());
}
function twice(c) {
  return ++c, c++;
}
function late(o) {
  var v;
  const { k = v = L(2), ...r } = o;
  return [k, v, r];
}
function later(list) {
  var w;
  for (var i = 0; i < 2; i++) {
    const { q = w = i } = list;
    L(w);
  }
  return w;
}
function swap(c) {
  let v;
  [v, c] = [c, v];
  return [v, c];
}
function self(c) {
  let v;
  box.k = (L(1), v);
  return v;
}
function read(s) {
  var ch;
  var at = 0;
  var n = 0;
  while (ch = s.charAt(at++)) {
    ch = "abc".indexOf(ch);
    n += ch;
  }
  return n;
}
function load(o) {
  var t;
  if (o.loader && (t = o.loader())) {
    return t;
  }
  return null;
}
function run(f, ...a) {
  let r;
  try {
    r = f(...a);
  } catch (e) {
    r = "E" + e;
  }
  console.log(JSON.stringify([r, log, box]));
  log = [];
}
var log = [];
var box = { k: 1, f: x => x };
(function(e) {
  e.A = 1;
}(ns ||= {}));
const fact = function f(n) {
  if (n < 2) {
    return 1;
  }
  return n * f(n - 1);
};
run(same, 0);
run(same, 1);
run(same, NaN);
run(other, NaN);
run(other, 1);
run(keyed, 4);
run(keyed, 0);
run(update, 1);
run(update, 0);
run(pattern());
run(twice, 1);
run(late, {});
run(late, { k: 5, m: 6 });
run(later, {});
run(swap, 7);
run(self, 1);
box.k = 1;
run(read, "cab");
run(load, {});
run(load, { loader: () => 3 });
console.log(JSON.stringify(ns), fact(5));
