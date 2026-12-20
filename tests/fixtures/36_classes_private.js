class Shape {
  static count = 0;
  #id;
  constructor(name) { this.name = name; this.#id = ++Shape.count; }
  get id() { return this.#id; }
  area() { return 0; }
  toString() { return `${this.name}#${this.#id}(${this.area().toFixed(2)})`; }
  static isShape(o) { return #id in o; }
}
class Circle extends Shape {
  constructor(r) { super("circle"); this.r = r; }
  area() { return Math.PI * this.r ** 2; }
}
class Sq extends Shape {
  side = 2;
  area() { return this.side * this.side + super.area(); }
}
const shapes = [new Circle(1), new Sq("sq"), new Circle(2)];
console.log(shapes.map(String).join(" "), Shape.isShape(shapes[0]), Shape.isShape({}));
const fib = function f(n) { return n < 2 ? n : f(n - 1) + f(n - 2); };
console.log(fib(15));
function* take(it, n) { let i = 0; for (const v of it) { if (i++ >= n) return; yield v; } }
function* nat() { let n = 0; while (true) yield n++; }
console.log([...take(nat(), 5)]);
const m = new Map([[1, "a"], [2, "b"]]);
for (const [k, v] of m) console.log(k, v);
let out = [];
outer: for (const a of [1, 2, 3]) {
  for (const b of [1, 2, 3]) {
    if (b === 2) continue outer;
    if (a === 3) break outer;
    out.push(a + "" + b);
  }
}
console.log(out.join());
try { null.x; } catch ({ name, message }) { console.log(name); }
const res = (() => { try { return "try"; } finally { console.log("fin"); } })();
console.log(res);
