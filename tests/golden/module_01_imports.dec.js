/* ===== Module: dep.js ===== */
function main() {
  return A + B;
}
function other() {
  return "other";
}
const A = 1;
const B = 2;
export { A, B, main as default, other };

/* ===== Module: main.js ===== */
import def, * as ns from "./dep.js";
import { A, B as C } from "./dep.js";
const local = A + C;
console.log(local, def, ns, A, C);
export { A, C as renamed, local };
