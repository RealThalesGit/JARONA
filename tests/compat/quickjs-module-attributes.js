// What a module asks for the modules it imports (QuickJS 2025-09 and later).
import data from "./d.json" with { type: "json" };
import * as all from "./d.json" with { type: "json" };
import { a } from "./n.js";
export { default as again } from "./d.json" with { type: "json" };
print(data.k, all.default.k, a);
const later = await import("./d.json", { with: { type: "json" } });
print(later.default.k);
