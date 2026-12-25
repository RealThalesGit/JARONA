function inner(h) {
  let _t1;
  _t1 = h();
  switch (_t1) {
    case 4:
      console.log("kept is", kept);
      function g() {}
  }
}
function thrown(b) {
  let _t1;
  try {
    if (b != 1) {
      _t1 = count();
      if (count()) {
        throw _t1 - 2;
      }
      throw _t1 - 2;
    }
  } finally {
    try {} finally {}
  }
}
function own(v) {
  var arguments = v + 1;
  return arguments;
}
let x;
let out = [];
const f = n => {
  out.push(n);
  return n;
};
class Fields {
  a = x = f(5);
  b = (x = 6, [x, f(x), this.w ??= f(7)]);
  c = x += 2;
  d = f(1) ? x = 3 : 4;
  #p = x = 11;
  static s = x = f("static");
  get p() {
    return this.#p;
  }
}
const c = new Fields();
console.log(JSON.stringify(c), c.p, Fields.s, x, out.join(" "));
var kept = 0;
inner(() => 4);
var n = 0;
const count = () => ++n && 0;
try {
  thrown(5);
} catch (e) {
  console.log(e, n);
}
var y = 0;
var scope = { y: 1 };
with (scope) {
  (function() {
    y = (delete scope.y, 2);
  }());
}
console.log(scope.y, y);
console.log(own(1));
