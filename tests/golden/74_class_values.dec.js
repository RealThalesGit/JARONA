const log = [];
const s = Symbol("sy");
let n = 0;
const k = v => {
  log.push(v);
  return v;
};
const o = {
  a: class a {},
  [k("b")]: class {
    m() {
      return 1;
    }
  },
  [s]: class extends Array {},
  [k("c")]: class Named {
    x() {
      return Named.name;
    }
  },
  d: 1,
  [k("e") + n++]: class {
    [k("f")] = 2;
    static [k("g")]() {}
  }
};
log.push(o.a.name, o.b.name, o[s].name, o.c.name, new o.c().x(), o.e0.name, new o.e0().f, new o.b().m());
class T {
  static [k("h")] = class {
    static q = this.name;
  };
  [k("i")] = class {};
  static j = class j {};
}
log.push(T.h.name, T.h.q, new T().i.name, T.j.name);
const { [k("z")]: Z = class Z {} } = {};
log.push(Z.name);
const f = x => ({ [x]: class {
  v = x;
} });
log.push(new (f("w").w)().v);
console.log(log.join());
