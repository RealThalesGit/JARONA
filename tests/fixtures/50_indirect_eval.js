// a direct eval sees the caller's variables, an indirect one the globals
var where = "global";
function direct() {
  var where = "local";
  return eval("where");
}
function indirect(code) {
  var where = "local";
  return (0, eval)(code);
}
function alias(code) {
  var where = "local";
  const run = eval;
  return run(code);
}
(0, eval)("var made = 'by eval';");
console.log(direct(), indirect("where"), alias("where"), made);
