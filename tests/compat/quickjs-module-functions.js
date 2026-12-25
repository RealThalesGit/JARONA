// Functions of a module are there before the code runs (QuickJS 2026 tells
// them from variables that hold one).
export function twice(a) {
  return a + other(a);
}
function other(a) {
  return a;
}
export var held = function () {
  return 3;
};
export async function* gen() {}
console.log(twice(2), typeof held);
