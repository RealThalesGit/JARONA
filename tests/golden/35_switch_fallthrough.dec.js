function classify(x) {
  switch (typeof x) {
    case "number":
      if (x > 10) {
        return "big";
      }
    case "bigint":
      return "num";
    case "string":
    case "symbol":
      return "str";
    default:
      return "other";
  }
}
function sum(...xs) {
  let t = 0;
  for (const x of xs) {
    if (!(x < 0)) {
      t += x;
    }
  }
  return t;
}
function fact(n) {
  if (n <= 1) {
    return 1;
  }
  return n * fact(n - 1);
}
console.log([1, 20, 2n, "a", Symbol(), {}].map(classify).join());
console.log(sum(1, -2, 3, 4));
let s = "";
for (let i = 0; i < 10; i++) {
  if (!(i % 2)) {
    if (i > 7) {
      break;
    }
    s += i;
  }
}
console.log(s);
const o = {
  a: 1,
  get b() {
    return this.a + 1;
  },
  ["c" + 1]: 3,
  4: "four"
};
console.log(o.b, o.c1, o[4], JSON.stringify(o));
let x = 5;
let y = 0;
y += x > 3 ? x * 2 : x - 1;
y ||= 100;
x &&= y;
let z = null;
z ??= "def";
console.log(x, y, z);
const arr = [3, 1, 2].sort((a, b) => a - b);
const [first, ...others] = arr;
console.log(first, others, arr.includes(2) && !arr.includes(9));
console.log(fact(10), 2 ** 10, -(2 ** 2), (-2) ** 2, 7 % 3, 1 / 0, -0 === 0);
console.log(typeof undefinedVar, undefined, delete o.a, "a" in o, o instanceof Object);
