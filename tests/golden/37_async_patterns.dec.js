async function delay(v, ms) {
  return new Promise(r => setTimeout(() => r(v), ms));
}
async function main() {
  const a = await delay(1, 5);
  let total = a;
  for (let i = 0; i < 3; i++) {
    total += await delay(i, 1);
  }
  try {
    await Promise.reject(new Error("boom"));
  } catch (e) {
    total += e.message.length;
  }
  const results = await Promise.all([delay("x", 1), delay("y", 2)]);
  console.log(total, results.join(""));
  const o = {
    n: 1,
    inc() {
      this.n++;
      return this;
    }
  };
  console.log(o.inc().inc().n, o?.missing?.deep, o.inc?.().n);
  let i$1 = 0;
  do {
    i$1 += 2;
  } while (i$1 < 7);
  console.log(i$1);
  const tag = (s, ...v) => s.raw.map((x, j) => x + (v[j] ?? "")).join("");
  console.log(tag`a${1}b${2}\n`);
  const { a: aa = 10, b: { c = 3 } = {}, ...rest } = { a: undefined, d: 4, e: 5 };
  console.log(aa, c, rest);
  let [p = 1, [q] = [2]] = [];
  console.log(p, q);
  console.log([..."héllo"].reverse().join(""), String.raw`x\ty`);
}
main();
