/* destructuring with defaults, renames, rest and nesting */
function f({ a, b: bee = 5, ...rest }) { return a + bee + Object.keys(rest).length; }
console.log(f({ a: 1, c: 3, d: 4 }));
const [x, , y = 7, ...zs] = [1, 2, undefined, 4, 5];
console.log(x, y, zs.join("+"));
const { p: { q } } = { p: { q: "deep" } };
console.log(q);
function g([m, n] = [3, 4]) { return m * n; }
console.log(g(), g([2, 2]));
let s = 0;
for (const [k, v] of Object.entries({ u: 1, w: 2 })) s += v + k.length;
console.log(s);
let a1 = 1, b1 = 2;
[a1, b1] = [b1, a1];
console.log(a1, b1);
