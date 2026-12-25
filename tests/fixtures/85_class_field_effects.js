// Values of class fields with assignments in them, and temporaries, `with`
// and a variable `arguments`.
let x;
let out = [];
const f = (n) => (out.push(n), n);
class Fields {
  a = (x = f(5));
  b = [(x = 6), f(x), (this.w ??= f(7))];
  c = (x += 2);
  d = f(1) ? (x = 3) : 4;
  #p = (x = 11);
  static s = (x = f("static"));
  get p() {
    return this.#p;
  }
}
const c = new Fields();
console.log(JSON.stringify(c), c.p, Fields.s, x, out.join(" "));
// the function has a temporary of its own, the script another one
var kept = 0;
function inner(h) {
  switch (h()) {
    case 4:
      console.log("kept is", kept);
      function g() {}
  }
}
inner(() => 4);
// `f()` is tested and used again, in a `throw` out of a `try`
var n = 0;
const count = () => ++n && 0;
function thrown(b) {
  try {
    if (b != 1) {
      throw count() - (count() || b, 2);
    }
  } finally {
    try {
    } finally {
    }
  }
}
try {
  thrown(5);
} catch (e) {
  console.log(e, n);
}
// `with` looks for `y` before the value is there, also in a function
var y = 0;
var scope = { y: 1 };
with (scope) {
  (function () {
    y = (delete scope.y, 2);
  })();
}
console.log(scope.y, y);
function own(v) {
  arguments = v + 1;
  return arguments;
}
console.log(own(1));
