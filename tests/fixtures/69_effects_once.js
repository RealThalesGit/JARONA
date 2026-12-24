// Values with effects are evaluated once, wherever they are used.
var log = [], box = { k: 1, f: x => x };
function L(x) { log.push(x); return x; }
function K() { log.push("K"); return "k"; }
function O() { log.push("O"); return box; }
function same(c) { return L(c) === c || (c ? L(1) : L(2)); }
function other(c) { return L(c) !== c && O().f(3); }
function keyed(c) { return box[K()] && (box[K()] = c); }
function update(c) { if (c) throw box[K()]++; O().k += c; }
function pattern() { return () => ({ k: box.z } = O()); }
function twice(c) { return ((c++), c++); }
function late(o) { var v; const { k = (v = L(2)), ...r } = o; return [k, v, r]; }
function later(list) { for (var i = 0; i < 2; i++) { var w; const { q = (w = i) } = list; L(w); } return w; }
function swap(c) { var v; [v, c] = [c, v]; return [v, c]; }
function self(c) { var v; box.k = v = (L(1), v); return v; }
function read(s) { var ch, at = 0, n = 0; while ((ch = s.charAt(at++))) { ch = "abc".indexOf(ch); n += ch; } return n; }
function load(o) { if (o.loader) { var t = o.loader(); if (t) return t; } return null; }
var ns;
(function (e) { e.A = 1; })(ns || (ns = {}));
const fact = function f(n) { return n < 2 ? 1 : n * f(n - 1); };
function run(f, ...a) { let r; try { r = f(...a); } catch (e) { r = "E" + e; } console.log(JSON.stringify([r, log, box])); log = []; }
run(same, 0); run(same, 1); run(same, NaN); run(other, NaN); run(other, 1); run(keyed, 4); run(keyed, 0);
run(update, 1); run(update, 0); run(pattern()); run(twice, 1); run(late, {}); run(late, { k: 5, m: 6 });
run(later, {}); run(swap, 7); run(self, 1); box.k = 1; run(read, "cab"); run(load, {}); run(load, { loader: () => 3 });
console.log(JSON.stringify(ns), fact(5));
