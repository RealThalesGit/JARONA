function p(z = []) {
  const a = () => z.length;
  return [this === undefined, a()];
}
function q(z = 1) {
  if (this) {
    return z;
  }
  return 0;
}
function r(a, b = a * 2, { c = 4 } = {}, ...rest) {
  return [a, b, c, rest.length];
}
function s(a, g = () => a, h = { a: a }) {
  a = 9;
  return [a, g(), h.a];
}
function t(a, b = 1) {
  a = a === undefined ? 5 : a;
  return a + b;
}
function* u(a = 1, b = a) {
  yield a;
  yield b;
}
async function v(a, b = 2) {
  return a + await b;
}
function w(a, b = function a() {
  return typeof a;
}) {
  return [a, b()];
}
function y([a, b = 3] = [1], c = b) {
  return [a, b, c];
}
function x(a, b = class b {
  m(a) {
    return a;
  }
}) {
  return new b().m(a);
}
class A {
  m(e, t = 0) {
    return [this.k, e, t];
  }
  n(e, t = 0) {
    this.k = 1;
    const f = () => this.k + t;
    return f();
  }
  o(e, t = true) {
    return e + t;
  }
}
const a = new A();
console.log(a.m.length, a.n.length, a.o.length, p.length, q.length, a.m(1), a.n(1), a.o(1), p.call(1), q.call(1));
console.log([r, s, t, u, v, w, y].map(f => f.length).join(), r(1), r(1, 2, { c: 3 }, 4), s(1), t(), [...u()], w(1), y());
v(1).then(console.log);
let fact = function self(n) {
  if (n < 2) {
    return 1;
  }
  return n * self(n - 1);
};
const o = { r: function r2() {
  return () => r2.name;
} };
console.log(x.length, x(4), fact(5), o.r()());
