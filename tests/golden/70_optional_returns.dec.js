function L(x) {
  log.push(x);
  return x;
}
function O() {
  log.push("O");
  return deep;
}
function plain(x) {
  return x?.f(L(3));
}
function early(x) {
  if (x == null) {
    return;
  }
  return x.f(L(4));
}
function inside(x) {
  for (const e of [x]) {
    if (e) {
      return e.a?.zz?.(L(5));
    }
  }
  return "none";
}
function once() {
  return O().f?.(L(6));
}
function missing() {
  return O().zz?.(L(7));
}
function computed() {
  O()[L("f")]?.(L(8));
}
function removed() {
  return delete O()?.zz;
}
function either(x, y) {
  return x || (y ? L(9) : L(10));
}
function both(x, y) {
  return x && (y ? L(11) : L(12));
}
function nullish(x, y) {
  return x ?? (y ? L(13) : L(14));
}
var log = [];
const deep = {
  a: { b: {
    c(x) {
      return { d: y => [x, y, this === deep.a.b] };
    }
  } },
  f(x) {
    return [this === deep, x];
  }
};
class Box {
  constructor(p) {
    this.#p = p;
    this.k = p;
  }
  #p;
  last() {
    this.k?.f(1);
  }
  call() {
    return this.k?.f?.(L(2));
  }
  chain() {
    return this.k?.a?.b.c(1)?.d(2);
  }
  secret() {
    return this.#p?.a;
  }
  drop() {
    return delete this.k?.zz;
  }
}
for (const p of [deep, null, undefined, 0]) {
  const b = new Box(p);
  const r = [];
  for (const f of [() => b.last(), () => b.call(), () => b.chain(), () => b.secret(), () => b.drop(), () => plain(p), () => early(p), () => inside(p), once, missing, computed, removed, () => either(p, 1), () => both(p, 0), () => nullish(p, 1)]) {
    try {
      r.push(f() ?? "nothing");
    } catch (e) {
      r.push(e.name);
    }
  }
  console.log(JSON.stringify(r), log.join());
  log = [];
}
