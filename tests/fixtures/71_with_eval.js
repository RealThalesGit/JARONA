// `with`, names that only `eval` uses, `delete super.x`, bound names.
var log = [];
function L(x) { log.push(x); return x; }
var y = "global";
function simple(o) { with (o) { L(x); y = 1; } return y; }
function nested(o, p) {
  var q = 1, seen = [];
  for (const k of [1, 2]) {
    with (o) {
      if (x > k) { q++; seen.push(q, x); continue; }
      with (p) { seen.push(() => x + k); }
    }
    seen.push("end" + k);
  }
  return seen.map(f => f.call ? f() : f);
}
function leaves(o) { with (o) { return typeof x; } }
function guarded(o) { with (L(o)) { try { x(); } catch (e) { L(e.name); } finally { delete x; } } return "x" in o; }
function counts() {
  var tab = [];
  for (let i = 0; i < 2; i++) tab.push(() => i);
  for (let i = 0; i < 3; i++) { let f = function () { eval("tab.push(function () { return i; })"); }; f(); }
  return tab.map(f => f());
}
function scoped(a = eval("var c = 1"), b = c) { return b; }
function removes() { var o = { f() { delete super.a; } }; try { o.f(); } catch (e) { return e.name; } }
function names() { function inner() {} var later = function () {}; return [inner.name, later.name, inner.bind().name]; }
function sealed() { const a = 1; try { eval("a = 2"); } catch (e) { return e.name; } return a; }
console.log(simple({ x: 1, y: 2 }), y, simple({ x: 3 }), y);
console.log(nested({ x: 2 }, { x: 9 }).join(), leaves({ x: 1 }), leaves({}), guarded({ x: 4 }));
console.log(counts().join(), scoped(), removes(), names().join(), sealed(), log.map(String).join());
