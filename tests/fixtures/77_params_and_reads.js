// Parameters with copies, patterns whose variables change inside expressions,
// and unused reads of globals that do not exist, which throw.
var out = [], a = 1, b = 2, o = { x: 1 };
var str = String;
function f(x) { return x; }
const T = {
  copy(p = 4, { x: q } = { x: 1 }) { let c = p; c++; return [p, c, q]; },
  copyLoop(p = 4, { x: q } = { x: 1 }) { let c = p; while (c < 9) { c += p; } return c + q; },
  copyPlain(p) { let c = p; c++; return [p, c]; },
  copyClosure(p = 4, { x: q } = { x: 1 }) { let c = p; const g = () => c++; g(); return [p, c]; },
  other(p, q = 2) { q = p; return [p, q]; },
  first(p = 1, q) { p = q; return [p, q]; },
  step({ x: p } = o) { out.push(str((void (p += f(1)), b))); return p; },
  stepPlain({ x: p }) { out.push(str((p += f(1), b))); return p; },
  stepArray([p]) { out.push(p += f(1), b); return p; },
  local(q) { var { x: p } = q; out.push(str((p += f(1), b))); return p; },
  equal() { return ((missing === missing) ? a : a); },
  dropped() { return str((void missing, o.x) || a); },
  compared() { if (missing !== 2) { } return 1; },
  negated() { for (let i = 0; i < 2; i++) { if (!missing) continue; } return 1; },
  looped() { do { if ("s" !== missing) continue; } while (!b); return 1; },
  asked() { if (typeof missing === "x") { } return typeof missing; },
};
for (const k in T) {
  let r;
  try { r = T[k](k === "stepArray" ? [5] : k === "copyPlain" ? 1 : k === "step" ? undefined : { x: 3 }); } catch (e) { r = e.name; }
  console.log(k, JSON.stringify(r), out.join());
}
