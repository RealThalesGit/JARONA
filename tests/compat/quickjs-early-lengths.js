// `length` of functions with patterns: these releases do not count them.
let w = 1;
const f = (u = (w = 4), { x: z = 3 } = {}) => [u, z];
const g = ({ x } = {}, u) => [u, x];
const h = (a, [c], b = 1) => [a, b, c];
console.log(f.length, g.length, h.length, String([f(), g(), h(1, [2])]), w);
// `||=` came later than 2020-07-05
var ns;
(function (n) { n.k = 1; })(ns || (ns = {}));
console.log(ns.k);
