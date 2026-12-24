function kinds(x) {
  return [typeof x === "function", typeof x === "undefined", typeof missing === "undefined", x === undefined];
}
function calls(f) {
  if (typeof f === "function") {
    return f();
  }
  return typeof f;
}
console.log(kinds(kinds).join(), kinds().join(), kinds(1).join(), calls(() => 7), calls(2));
