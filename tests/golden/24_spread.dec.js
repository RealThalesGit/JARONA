function sum(...nums) {
  return nums.reduce((a, b) => a + b, 0);
}
function first(head, ...tail) {
  return head + tail.length;
}
const arr = [1, 2, 3];
+/* internal 1 */ undefined + 1;
console.log(sum(...arr), sum(0, ...arr, 4));
const merged = [...arr, ...[4, 5]];
console.log(merged.length);
const o1 = { a: 1, b: 2 };
const o2 = { ...o1, b: 3, c: 4 };
console.log(JSON.stringify(o2));
console.log(Math.max(...arr));
console.log(first(9, 8, 7));
