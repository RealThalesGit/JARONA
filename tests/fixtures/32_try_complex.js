/* try/finally inside loops with break/continue, nested try, rethrow */
function loopy() {
  const log = [];
  for (let i = 0; i < 4; i++) {
    try {
      if (i === 1) continue;
      if (i === 3) break;
      log.push("t" + i);
    } finally {
      log.push("f" + i);
    }
  }
  return log.join(",");
}
console.log(loopy());
function nested() {
  try {
    try { throw new Error("in"); }
    catch (e) { throw new Error("re:" + e.message); }
    finally { console.log("inner finally"); }
  } catch (e2) { return e2.message; }
}
console.log(nested());
function noBinding() { try { JSON.parse("{"); } catch { return "bad json"; } }
console.log(noBinding());
