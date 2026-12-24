function outer(x) {
  return function inner(y) {
    return () => x + y + arguments.length;
  };
}
function sw(x, y) {
  switch (x) {
    case "a":
      let t = y * 2;
      switch (y) {
        case 1:
          return "a1:" + t;
      }
      return "a:" + t;
    default:
      return "def";
    case "b":
      return "b";
  }
}
function* g() {
  try {
    yield 1;
    yield 2;
  } finally {
    console.log("gen cleanup");
  }
}
const base = {
  greet() {
    return "hi";
  }
};
const child = {
  __proto__: base,
  greet() {
    return super.greet() + "!";
  }
};
console.log(child.greet());
class A {
  constructor() {
    this.kind = new.target.name;
  }
  get v() {
    return 1;
  }
}
class B extends A {
  get v() {
    return super.v + 1;
  }
  set w(x) {
    super.w = x;
  }
}
const Anon = class Anon {
  m() {
    return "anon";
  }
};
console.log(new B().kind, new B().v, new Anon().m(), typeof class {});
console.log(outer(1)(2)());
let errs = [];
for (const v of [1, 2]) {
  try {
    throw v;
  } catch (e) {
    errs.push(() => e * 10);
  }
}
console.log(errs.map(f => f()).join());
let n = 0;
while (true) {
  n++;
  if (n !== 2 && n > 4) {
    break;
  }
}
console.log(n);
while (true) {
  n--;
  if (n < 2) {
    break;
  }
}
console.log(n);
const o = {
  a: { b: () => 5, arr: [1, 2] },
  m() {
    return this;
  }
};
const key = "arr";
console.log(o?.a?.[key]?.[1], o.a.b?.(), o.zz?.(), o.m?.().a.b(), delete o?.a?.zzz);
console.log(`outer ${`inner ${2}`} ${o.a ? "yes" : "no"}`);
console.log(/a.b/su.flags, "😀".length, [..."😀"].length, 1e+21, 0.1 + 0.2, -0, 1 / -0, NaN, 255, 1000);
let i = 3;
let acc = "";
while (i--) {
  acc += i;
}
console.log(acc);
console.log(sw("a", 1), sw("a", 2), sw("b"), sw("z"));
for (const v of g()) {
  console.log(v);
  break;
}
const tf = () => {
  try {
    throw new Error("x");
  } finally {
    return "finally wins";
  }
};
console.log(tf());
var x = 10;
let x$1 = 20;
console.log(x$1);
console.log(x);
console.log(typeof notDefined, function() {
  return typeof this;
}(), [1, [2, [3]]].flat(Infinity));
