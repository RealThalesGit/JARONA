function loopy() {
  const log = [];
  for (let i = 0; i < 4; i++) {
    try {
      if (i !== 1) {
        if (i === 3) {
          break;
        }
        log.push("t" + i);
      }
    } finally {
      log.push("f" + i);
    }
  }
  return log.join(",");
}
function nested() {
  try {
    try {
      throw new Error("in");
    } catch (e) {
      throw new Error("re:" + e.message);
    } finally {
      console.log("inner finally");
    }
  } catch (e2) {
    return e2.message;
  }
}
function noBinding() {
  try {
    JSON.parse("{");
    return;
  } catch {
    return "bad json";
  }
}
console.log(loopy());
console.log(nested());
console.log(noBinding());
