// QuickJS 2020-07-05 and 2020-09-06 give one opcode two meanings; what
// surrounds it tells them apart.
function kinds(x) {
  return [typeof x === "function", typeof x === "undefined", typeof missing === "undefined", x === undefined];
}
function calls(f) {
  if (typeof f === "function") return f();
  return typeof f;
}
console.log(kinds(kinds).join(), kinds().join(), kinds(1).join(), calls(() => 7), calls(2));
