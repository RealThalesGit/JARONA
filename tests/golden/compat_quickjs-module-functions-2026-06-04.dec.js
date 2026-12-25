/* ===== Module: quickjs-module-functions.js ===== */
function twice(a) {
  return a + other(a);
}
function other(a) {
  return a;
}
async function* gen() {}
var held = function() {
  return 3;
};
console.log(twice(2), typeof held);
export { twice, held, gen };
