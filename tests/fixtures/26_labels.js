/* labelled loops, break/continue to outer loops, do-while and while(true) */
const out = [];
outer: for (let i = 0; i < 4; i++) {
  for (let j = 0; j < 4; j++) {
    if (j === 2) continue outer;
    if (i === 3) break outer;
    out.push(i * 10 + j);
  }
}
console.log(out.join(","));
let n = 0;
do { n += 3; } while (n < 10);
console.log(n);
let k = 0;
while (true) {
  k++;
  if (k > 5) break;
}
console.log(k);
let w = 10;
while (w > 0) { w -= 3; if (w === 4) continue; }
console.log(w);
