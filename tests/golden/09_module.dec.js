/* ===== Module: 09_module.js ===== */
function area(r) {
  return PI * r * r;
}
function circumference(r) {
  return 2 * PI * r;
}
const PI = 3.14159;
const internal = 42;
export { PI, area, circumference as default };
