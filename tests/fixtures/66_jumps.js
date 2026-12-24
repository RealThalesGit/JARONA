// Jumps past the end of a block: `break` and `continue` in a `switch`, an
// `if` or a `try`, in loops that run once, and conditions with constants.
var log = typeof console !== "undefined" ? console.log : print;
var a = 1, out = [];
function L(x) { out.push(typeof x === "function" ? x() : x); return x; }
function switchInLoop(c) { do { switch (c | 0) { case 0: default: if (c > 1) continue; } L("x"); } while (((--c) && (a = L(c)), null)); }
function switchInBlock(c) { l: { switch (c) { case 1: L("1"); case 3: if (a) { break l; } L("m"); } L("x"); } L("end"); }
function tryInLoop(c) { do { try { if (c) { continue; } L("t"); } finally { L("f"); } let k = c + 1; L(() => k); } while (0); L("end"); }
function tryLast(c) { try { do { if (--c) { if (a || L(c)) continue; L("y"); } try { } finally { L("f"); } } while (0); } catch (e) { } L("end"); }
function functionInElse(c) { do { L(c); if (c > 1) { if (c && a) continue; } else { function f() { return "f"; } } L(typeof f); } while (L(--c) > 0); }
function constantArm(c) { out.push(((c >> 1) || (0 && a)) ? L("A") : --c); try { } catch (e) { } }
function outOfFinally(c) { for (const v of [1, 2]) { try { if (c > v) break; L("t"); } finally { L("f"); } let k = v; L(() => k); } L("end"); }
for (const f of [switchInLoop, switchInBlock, tryInLoop, tryLast, functionInElse, constantArm, outOfFinally]) {
  for (const c of [0, 1, 2, 3]) { out = []; a = 1; f(c); log(c, out.join(), a); }
}
// A value that was just assigned, and changed at once.
function assignedAndChanged(c) { L((c -= (a = 2), c--) ? "x" : a--); L(c++ + (c -= L(2), --c)); L([c = L(5), c++, c]); }
for (const c of [0, 1, 2, 3]) { out = []; a = 1; assignedAndChanged(c); log(c, out.join(), a); }
