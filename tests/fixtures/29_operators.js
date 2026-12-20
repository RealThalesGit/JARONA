/* operator precedence, unary operators, comma, exponent, typeof/void/delete/in */
const a = 2, b = 3, c = 4;
console.log(a + b * c, (a + b) * c, a ** b ** 2, (-a) ** 2, -(a ** 2));
console.log(a - (b - c), a - b - c, a / (b * c), (a, b, c));
console.log(typeof a, typeof undefinedThing, void 0, !a, ~b, -c, +"5");
const o = { k: 1, m: 2 };
delete o.k;
console.log("k" in o, "m" in o, o instanceof Object);
console.log(a < b === b < c, (a & b) | c, a << 2 >> 1, -8 >>> 28);
let i = 0;
const arr = [i++, ++i, i--, --i];
console.log(arr.join(","), i);
console.log(a > b ? "gt" : a === b ? "eq" : "lt");
const big = 2n ** 64n;
console.log(String(big), 0.1 + 0.2, 1e21, 1.5e-7);
