/* arrow functions, lexical this and concise bodies */
const sq = x => x * x;
const add = (a, b) => a + b;
const mk = () => ({ v: 1 });
const block = (n) => { const r = n + 1; return r * 2; };
console.log(sq(4), add(2, 3), mk().v, block(3));
const obj = {
  base: 10,
  run() { return [1, 2, 3].map(x => x + this.base); },
};
console.log(obj.run().join(","));
const asyncArrow = async (x) => x * 3;
asyncArrow(5).then(v => console.log("async", v));
const nested = a => b => c => a + b + c;
console.log(nested(1)(2)(3));
