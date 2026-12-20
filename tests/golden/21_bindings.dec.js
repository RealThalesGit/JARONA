function compute(a, b) {
  const counter = a + b;
  return counter + label;
}
function main() {
  const values = [compute(20, 21), label];
  return values.join(" ");
}
const label = "keep-me";
console.log(main());
