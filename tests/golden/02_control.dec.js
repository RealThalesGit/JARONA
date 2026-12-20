function classify(n) {
  if (n < 0) {
    return "negative";
  }
  if (n === 0) {
    return "zero";
  }
  if (n < 10) {
    return "small";
  }
  return "large";
}
let i = 0;
for (; i < 5; i++) {
  console.log(i);
}
for (let j = 0; j < 3; j++) {
  console.log("j", j);
}
let arr = [1, 2, 3];
for (let v of arr) {
  console.log("v", v);
}
console.log(classify(7));
