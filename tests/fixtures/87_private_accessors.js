// Private getters and setters, and `o[k] ??= v` with a key that is converted
// once.
class Setter {
  set #x(v) {
    this.v = v;
  }
  f(a) {
    this.#x = a;
    return this.v;
  }
}
class Getter {
  get #x() {
    return 1;
  }
  f() {
    return this.#x + this.#x;
  }
}
class Static {
  static get #x() {
    return 1;
  }
  static set #x(v) {
    console.log("set", v);
  }
  static f() {
    this.#x = 3;
    return this.#x;
  }
}
class All {
  #b = 3;
  get #a() {
    return 2;
  }
  #c() {
    return 4;
  }
  set #d(v) {
    this.#b = v;
  }
  f() {
    this.#d = this.#a + this.#b;
    return this.#c() + this.#b + this.#c.length;
  }
}
console.log(new Setter().f(3), new Getter().f(), Static.f(), new All().f());
let n = 0;
const key = {
  toString() {
    n++;
    return "a";
  },
};
const o = {};
o[key] ??= 1;
o[key] ||= 2;
o[key] &&= 0;
console.log(o.a, n);
