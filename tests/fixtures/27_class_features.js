/* class fields, static members, private members, getters/setters, computed keys */
const key = "dyn";
class Counter {
  count = 0;
  static instances = 0;
  #secret = 7;
  constructor(start) { this.count = start; Counter.instances++; }
  get double() { return this.count * 2; }
  set double(v) { this.count = v / 2; }
  inc() { this.count++; return this; }
  reveal() { return this.#secret; }
  static create() { return new Counter(1); }
  [key]() { return "computed"; }
}
const c = Counter.create().inc().inc();
console.log(c.count, c.double, c.reveal(), c.dyn(), Counter.instances);
c.double = 20;
console.log(c.count);
class Base { hello() { return "base"; } }
class Derived extends Base { hello() { return "derived+" + super.hello(); } }
console.log(new Derived().hello());
