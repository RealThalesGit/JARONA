function siblings(list) {
  for (let i = 0; i < 2; i++) {
    say("a", i);
  }
  for (let i = 5; i < 7; i++) {
    say("b", i);
  }
  for (const x of list) {
    say(x);
  }
  for (const x in list) {
    say(x);
  }
  try {
    null.x;
  } catch (e) {
    say(e.name);
  }
  try {
    null.x;
  } catch (e) {
    say("again", e.name);
  }
  try {
    null.x;
  } catch (e) {}
  let i$2 = "block";
  say(i$2);
  const i$3 = () => "closure";
  say(i$3());
}
function nested(e, i) {
  try {
    throw 1;
  } catch (e) {
    say(e);
    try {
      throw 2;
    } catch (e) {
      say(e);
    }
    say(e);
  }
  for (let i = 0; i < 2; i++) {
    let e = i * 2;
    say(e, i);
    for (let i = 8; i < 9; i++) {
      say(e, i);
    }
  }
  let e$4 = 7;
  let e$5 = 8;
  say(e$5);
  say(e$4);
  return say(e, i);
}
function captured(n) {
  const fs = [];
  let n$1 = 1;
  fs.push(() => n$1++);
  let n$2 = 10;
  fs.push(() => n$2++);
  fs.push(function(n) {
    return n;
  });
  for (let n = 0; n < 2; n++) {
    fs.push(() => n);
  }
  for (let k = n; k < n + 2; k++) {
    let n = k * 2;
    fs.push(() => n + k);
  }
  fs.push(() => n);
  return fs.map(f => f(3)).join();
}
function hoisted(a) {
  if (a) {
    var v = 1;
  }
  let w = v;
  say(w);
  let v$1 = 2;
  say(v$1);
  switch (a) {
    case 1:
      let v = 3;
      say(v);
    case 2:
      let z = 4;
      say(z);
  }
  switch (a) {
    case 1:
      let z = 5;
      say(z, v);
  }
  class C {
    m() {
      return 1;
    }
  }
  say(new C().m());
  let C$1 = class C {
    m() {
      return 2;
    }
  };
  say(new C$1().m());
  let C$2 = class C {
    me() {
      return C;
    }
  };
  const c = C$2;
  C$2 = 5;
  say(typeof new c().me(), C$2);
  class D {
    static n = 1;
    twin() {
      return new D();
    }
  }
  class E extends D {}
  say(new E().twin() instanceof D, E.n);
  if (a) {
    class E {}
    say(E.name);
  }
  return v;
}
function globals() {
  let log$1 = "local";
  say(log$1);
  let say$1 = "shadow";
  log.push(say$1);
  let print = 1;
  log.push(print);
}
function original(a) {
  let a$1 = a + 1;
  let a$2 = a$1 + 1;
  say(a$2);
  let a$3 = 9;
  say(a$3, a$1);
  return a$1;
}
function patterns(_arg0, ...s) {
  let p;
  var r;
  ({ p, q: [r] } = _arg0);
  for (const [p, r] of [[1, 2]]) {
    say(p, r);
  }
  for (const { p, r = p } of [{ p: 5 }]) {
    say(p, r);
  }
  let { p: p$3, ...s$1 } = { p: 1, t: 2 };
  say({ p: p$3, s: s$1 }.p, s$1.t);
  return say(p, r, s.length);
}
function literals(o, x) {
  o.name = "toString";
  o["not a name"] = 1;
  o.method = function() {
    return this === o;
  };
  say(o.method(), o.name, x.toString(), delete o.name, "name" in o);
  say(x + "ab", "a" + x + "bc", 3 + "a", "1" + 2 + 3, "a" + (1 + x));
  say(true, false, !!x, false, false, !NaN);
  if (x !== 0 && o !== undefined) {
    say("yoda");
  }
  say(x < 3, x > 3, x <= 3, x >= 3, x == "1", x == null, typeof x == "number");
  const { name: n = 5 } = o;
  const p = { ["__proto__"]: 1, ab: 2, "c d": 3 };
  const _static_computed_field_0 = "stat";
  class K {
    static [_static_computed_field_0] = 2;
    ["constructor"]() {
      return 1;
    }
    mn() {
      return 3;
    }
  }
  return [n, Object.keys(p).join(), K.stat, new K().mn(), o?.method?.()].join();
}
function classes(C) {
  let C$1 = class C {
    m() {
      return 1;
    }
  };
  say(new C$1().m());
  let C$2 = class C {
    me() {
      return C;
    }
  };
  say(typeof new C$2().me());
  const C$3 = class C {
    me() {
      return C;
    }
  };
  try {
    throw new TypeError("'C' is read-only");
  } catch (e) {
    say(e.name);
  }
  say(new C$3().me() === C$3);
  for (let i = 0; i < 2; i++) {
    class C {
      static s = C.name;
      me() {
        let C$1 = i;
        say(C$1);
        return C;
      }
    }
    say(new C().me() === C, C.s);
  }
  return C;
}
function classInVar() {
  var C = class C {
    me() {
      return C;
    }
  };
  const o = C;
  say(typeof C, C === o);
  C = 3;
  return typeof new o().me() + C;
}
const log = [];
const say = (...a) => {
  log.push(a.join());
  return a.length;
};
siblings([3, 4]);
nested("param", "second");
log.push(captured(100));
say(hoisted(1), hoisted(2));
globals();
say(original(1));
patterns({ p: "p", q: ["r"] }, 1, 2);
say(literals({}, 1));
say(literals({}, 4));
say(classes(2));
say(classInVar(), typeof C);
console.log(log.join("|"));
