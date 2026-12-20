/* template literals, tagged templates, regular expressions */
const name = "w";
const n = 3;
console.log(`hello ${name}, ${n + 1} items`, `${n}${n}`, `plain`);
function tag(strs, ...vals) { return strs.raw.join("|") + vals.join(","); }
console.log(tag`a${1}b${2}c`);
const re = /ab+c/gi;
console.log("xABBCx".replace(re, "-"), /\d+/.test("a1"));
console.log("multi\nline".split("\n").length, 'quote\'s', "tab\t".length);
console.log("ünïcödé", "😀".length);
