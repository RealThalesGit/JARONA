function tag(strs, ...vals) {
  return strs.raw.join("|") + vals.join(",");
}
const name = "w";
const n = 3;
console.log(`hello ${name}, ${n + 1} items`, `${n}${n}`, "plain");
console.log(tag`a${1}b${2}c`);
const re = /ab+c/gi;
console.log("xABBCx".replace(re, "-"), /\d+/.test("a1"));
console.log("multi\nline".split("\n").length, "quote's", "tab\t".length);
console.log("ünïcödé", "😀".length);
