"use strip";
function p(...x) { (typeof console !== "undefined" ? console.log : print)(x.map(String).join(" ")); }
class A { #n = 1; pub = 5; static s = 7; constructor(a, b = 2) { this.a = a; this.b = b; } inc() { return ++this.#n; } get n() { return this.#n; } static has(o) { return o instanceof A; } }
class B extends A { x = 3; constructor(q) { super(q); this.q = q; } inc() { return super.inc() + 10; } }
class C { #m() { return 4; } go() { return this.#m(); } static #z = 6; static zz() { return C.#z; } }
function N() { return new.target === undefined; }
const o = { __proto__: { hi() { return "hi"; } }, hi() { return super.hi() + "!"; } };
const self = function () { return typeof this; };
const D = class { y = () => this; };
const a = new A(1), b = new B(9);
p(a.inc(), a.n, A.has(a), A.has({}), A.s, a.b, a.pub, b.inc(), b.x, b.q, b.a, new C().go(), C.zz(), N(), o.hi(), self.call(5), new D().y() instanceof D);
