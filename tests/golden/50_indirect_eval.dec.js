/* decompiler warnings:
 *   unsupported control opcode with_get_var (in <anonymous> at 0x0013)
 */
function direct() {
  var _var_ = (/* var object */ {});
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
var where = "global";
(0, eval)("var made = 'by eval';");
console.log(direct(), indirect("where"), alias("where"), made);
