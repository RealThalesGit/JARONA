const out = [];
L1: for (let i = 0; i < 4; i++) {
  for (let j = 0; j < 4; j++) {
    if (j === 2) {
      break;
    }
    if (i === 3) {
      break L1;
    }
    out.push(i * 10 + j);
  }
}
console.log(out.join(","));
let n = 0;
do {
  n += 3;
} while (n < 10);
console.log(n);
let k = 0;
while (true) {
  k++;
  if (k > 5) {
    break;
  }
}
console.log(k);
let w = 10;
while (w > 0) {
  w -= 3;
}
console.log(w);
