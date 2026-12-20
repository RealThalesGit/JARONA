function makeCounter() {
  let count = 0;
  return function() {
    count++;
    return count;
  };
}
function adder(x) {
  return function(y) {
    return x + y;
  };
}
const c = makeCounter();
console.log(c(), c(), c());
const add5 = adder(5);
console.log(add5(10));
