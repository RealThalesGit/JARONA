/* ===== Module: m.js ===== */
import data from "./d.json" with { type: "json" };
import * as all from "./d.json" with { type: "json" };
import { a } from "./n.js";
print(data.k, all.default.k, a);
const later = await import("./d.json", { with: { type: "json" } });
print(later.default.k);
export { default as again } from "./d.json" with { type: "json" };
