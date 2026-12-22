function p(..._arg0) {
  (typeof console === "undefined" ? print : console.log)(_arg0.map(String).join(" "));
}
function N() {
  _loc0 = new.target;
  return _loc0 === undefined;
}
_loc0 = "use strip";
_loc2 = (#n);
_loc3 = () => {
  _loc1 = (/* home object */ undefined);
  _loc0 = this;
  _loc0.#_ref6_0 = 1;
  _loc0.pub = 5;
};
_loc1 = class A {
  constructor(_arg0, _arg1) {
    _loc4 = this;
    _ref2_0 && _ref2_0.call(_loc4);
    _loc2 = _arg0;
    _loc3 = _arg1 === undefined ? _arg1 = 2 : _arg1;
    _loc4.a = _arg0;
    _loc4.b = _arg1;
  }
  inc() {
    _loc0 = this;
    return ++_loc0.#_ref3_0;
  }
  get n() {
    _loc0 = this;
    return _loc0.#_ref4_0;
  }
  static has(_arg0) {
    return _arg0 instanceof _ref5_0;
  }
};
(() => {
  _loc0 = this;
  _loc0.s = 7;
}).call(_loc1);
let A = _loc1;
_loc5 = () => {
  _loc1 = (/* home object */ undefined);
  _loc0 = this;
  _loc0.x = 3;
};
_loc4 = class B extends A {
  constructor(_arg0) {
    _loc1 = (/* active function */ undefined);
    _loc2 = new.target;
    _loc3 = super(_arg0);
    _ref8_0 && _ref8_0.call(_loc3);
    _loc3.q = _arg0;
    return _loc3;
  }
  inc() {
    _loc1 = (/* home object */ undefined);
    _loc0 = this;
    return super.inc.call(_loc0) + 10;
  }
};
let B = _loc4;
_loc7 = () => 4;
_loc8 = (#z);
_loc9 = () => {
  _loc1 = (/* home object */ undefined);
  _loc0 = this;
};
_loc6 = class C {
  constructor() {
    _loc0 = this;
    _ref14_0 && _ref14_0.call(_loc0);
  }
  go() {
    _loc0 = this;
    return _ref12_0.call(_loc0);
  }
  static zz() {
    return C.#z;
  }
};
(() => {
  _loc0 = this;
  _loc0.#_ref16_0 = 6;
}).call(_loc6);
let C = _loc6;
const o = {
  __proto__: {
    hi() {
      return "hi";
    }
  },
  hi() {
    _loc1 = (/* home object */ undefined);
    _loc0 = this;
    return super.hi.call(_loc0) + "!";
  }
};
const self = function() {
  _loc0 = this;
  return typeof _loc0;
};
_loc10 = () => {
  _loc1 = (/* home object */ undefined);
  _loc0 = this;
  _loc0.y = () => this;
};
class D {
  constructor() {
    _loc0 = this;
    _ref21_0 && _ref21_0.call(_loc0);
  }
}
const a = new A(1);
const b = new B(9);
_loc0 = p(a.inc(), a.n, A.has(a), A.has({}), A.s, a.b, a.pub, b.inc(), b.x, b.q, b.a, new C().go(), C.zz(), N(), o.hi(), self.call(5), new D().y() instanceof D);
