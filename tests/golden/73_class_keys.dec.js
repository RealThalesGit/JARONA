function part(n) {
  return class {
    [k("a" + n)]() {}
    [k("b" + n)] = 1;
    [k("c" + n)]() {}
    static [k("d" + n)] = 2;
    plain = 3;
  };
}
const log = [];
const k = n => {
  log.push(n);
  return n;
};
const id = (...a) => a;
new (part(1))();
const [C1, C2] = id(k("x"), class {
  [k("q1")]() {}
  [k("q2")] = 4;
  static [k("q3")] = 5;
}, class Z {
  [k("r1")] = Z.name;
  [k("r2")]() {}
}).slice(1);
log.push(JSON.stringify(new C1()), C1.q3, JSON.stringify(new C2()));
const o = { p: (k("sup"), class p extends Object {
  [k("e1")] = 1;
  get [k("e2")]() {
    return 2;
  }
  static [k("e3")] = this.name;
  other;
  [k("e4")];
  last = 9;
}) };
log.push(JSON.stringify(new o.p()), o.p.e3, Object.keys(new o.p()).join("/"));
let f = a => {
  let j = 0;
  return class {
    [j++] = "zero";
    [j++]() {
      return "one";
    }
    [j++] = a;
    static [j++] = j;
  };
};
log.push(JSON.stringify(new (f(5))()), f(1)[3], new (f(2))()[1]());
class M {
  [k("z1")] = M.#p;
  static #p = 1;
  static {
    log.push("sb1");
  }
  static [k("z2")] = k("v2");
  static {
    log.push("sb2");
  }
  [k("z3")]() {}
}
log.push(new M().z1);
for (let i = 0; i < 2; i++) {
  class L {
    [k("l" + i)] = i;
    [k("n" + i)]() {
      return i;
    }
  }
  log.push(JSON.stringify(new L()));
}
globalThis.export_ = class {
  [k("last")] = 1;
};
log.push(new export_().last);
console.log(log.join());
