/* spread in calls, arrays and objects, rest parameters */
function sum(...nums) { return nums.reduce((a, b) => a + b, 0); }
const arr = [1, 2, 3];
console.log(sum(...arr), sum(0, ...arr, 4));
const merged = [...arr, ...[4, 5]];
console.log(merged.length);
const o1 = { a: 1, b: 2 };
const o2 = { ...o1, b: 3, c: 4 };
console.log(JSON.stringify(o2));
console.log(Math.max(...arr));
function first(head, ...tail) { return head + tail.length; }
console.log(first(9, 8, 7));
