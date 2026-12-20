/* optional chaining, nullish coalescing and logical assignment */
const data = { user: { name: "ann", tags: ["x"] }, fn() { return 42; } };
console.log(data.user?.name, data.missing?.name, data.user?.tags?.[0]);
console.log(data.fn?.(), data.nofn?.());
const z = null;
console.log(z ?? "default", 0 ?? 1, "" || "empty", 1 && 2);
let la = null;
la ??= 5;
let lb = 0;
lb ||= 7;
let lc = 1;
lc &&= 9;
console.log(la, lb, lc);
