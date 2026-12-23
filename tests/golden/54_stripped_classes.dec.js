function p(..._arg1_0) {
  (typeof console === "undefined" ? print : console.log)(_arg1_0.map(String).join(" "));
}
function N() {
  return new.target === undefined;
}
class A {
  constructor(_arg2_0, _arg2_1 = 2) {
    this.a = _arg2_0;
    this.b = _arg2_1;
  }
  #n = 1;
  pub = 5;
  static s = 7;
  inc() {
    return ++this.#n;
  }
  get n() {
    return this.#n;
  }
  static has(_arg5_0) {
    return _arg5_0 instanceof A;
  }
}
class B extends A {
  constructor(_arg8_0) {
    super(_arg8_0);
    this.q = _arg8_0;
  }
  x = 3;
  inc() {
    return super.inc() + 10;
  }
}
class C {
  static #z = 6;
  #m() {
    return 4;
  }
  go() {
    return this.#m();
  }
  static zz() {
    return C.#z;
  }
}
const o = {
  __proto__: {
    hi() {
      return "hi";
    }
  },
  hi() {
    return super.hi() + "!";
  }
};
const self = function() {
  return typeof this;
};
const D = class D {
  y = () => this;
};
const a = new A(1);
const b = new B(9);
p(a.inc(), a.n, A.has(a), A.has({}), A.s, a.b, a.pub, b.inc(), b.x, b.q, b.a, new C().go(), C.zz(), N(), o.hi(), self.call(5), new D().y() instanceof D);
