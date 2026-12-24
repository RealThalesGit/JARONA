/* ===== Module: main.js ===== */
function k() {
  return typeof w;
}
const got = [];
while (got.length) {
  got.push("never");
}
try {
  got.push(k());
} finally {
  got.push("f");
}
var w = 1;
console.log(got.join());
export { k };
