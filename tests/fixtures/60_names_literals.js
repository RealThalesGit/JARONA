// the same name in several scopes, and literals as obfuscators spell them
const log = [];
const say = (...a) => (log.push(a.join()), a.length);

function siblings(list) {
  for (let i = 0; i < 2; i++) say("a", i);
  for (let i = 5; i < 7; i++) say("b", i);
  for (const x of list) say(x);
  for (const x in list) say(x);
  try { null.x; } catch (e) { say(e.name); }
  try { null.x; } catch (e) { say("again", e.name); }
  try { null.x; } catch (e) {}
  { let i = "block"; say(i); }
  { const i = () => "closure"; say(i()); }
}
siblings([3, 4]);

function nested(e, i) {
  try { throw 1; } catch (e) { say(e); try { throw 2; } catch (e) { say(e); } say(e); }
  for (let i = 0; i < 2; i++) { let e = i * 2; say(e, i); for (let i = 8; i < 9; i++) say(e, i); }
  { let e = 7; { let e = 8; say(e); } say(e); }
  return say(e, i);
}
nested("param", "second");

function captured(n) {
  const fs = [];
  { let n = 1; fs.push(() => n++); }
  { let n = 10; fs.push(() => n++); fs.push(function (n) { return n; }); }
  for (let n = 0; n < 2; n++) fs.push(() => n);
  for (let k = n; k < n + 2; k++) { let n = k * 2; fs.push(() => n + k); }
  fs.push(() => n);
  return fs.map((f) => f(3)).join();
}
log.push(captured(100));

function hoisted(a) {
  if (a) { var v = 1; }
  { let w = v; say(w); }
  { let v = 2; say(v); }
  switch (a) {
    case 1: { let v = 3; say(v); }
    case 2: let z = 4; say(z);
  }
  switch (a) { case 1: let z = 5; say(z, v); }
  { class C { m() { return 1; } } say(new C().m()); }
  { class C { m() { return 2; } } say(new C().m()); }
  { class C { me() { return C; } } const c = C; C = 5; say(typeof new c().me(), C); }
  { class D { static n = 1; twin() { return new D(); } } class E extends D {} say(new E().twin() instanceof D, E.n); }
  if (a) { class E {} say(E.name); }
  return v;
}
say(hoisted(1), hoisted(2));

function globals() {
  { let log = "local"; say(log); }
  { let say = "shadow"; log.push(say); }
  { let print = 1; log.push(print); }
}
globals();

function original(a) {
  let a$1 = a + 1;
  { let a$2 = a$1 + 1; say(a$2); }
  { let a = 9; say(a, a$1); }
  return a$1;
}
say(original(1));

function patterns({ p, q: [r] }, ...s) {
  for (const [p, r] of [[1, 2]]) say(p, r);
  for (const { p, r = p } of [{ p: 5 }]) say(p, r);
  { let { p, ...s } = { p: 1, t: 2 }; say({ p, s }.p, s.t); }
  return say(p, r, s.length);
}
patterns({ p: "p", q: ["r"] }, 1, 2);

function literals(o, x) {
  o["na" + "me"] = "to" + "Str" + "ing";
  o["not a " + "name"] = 1;
  o["me" + "thod"] = function () { return this === o; };
  say(o["me" + "thod"](), o.name, x["to" + "String"](), delete o["na" + "me"], "name" in o);
  say(x + "a" + "b", "a" + x + "b" + "c", 1 + 2 + "a", "1" + 2 + 3, "a" + (1 + x));
  say(!0, !1, !!x, ![], !!0, !NaN);
  if (0 !== x && undefined !== o) say("yoda");
  say(3 > x, 3 < x, 3 >= x, 3 <= x, "1" == x, null == x, "number" == typeof x);
  const { ["na" + "me"]: n = 5 } = o;
  const p = { ["__pro" + "to__"]: 1, ["a" + "b"]: 2, ["c d" + ""]: 3 };
  class K { ["const" + "ructor"]() { return 1; } static ["st" + "at"] = 2; ["m" + "n"]() { return 3; } }
  return [n, Object.keys(p).join(), K.stat, new K().mn(), o?.["met" + "hod"]?.()].join();
}
say(literals({}, 1)), say(literals({}, 4));

// a class sees a name of its own, apart from the variable that holds it
function classes(C) {
  { class C { m() { return 1; } } say(new C().m()); }
  { class C { me() { return C; } } say(typeof new C().me()); }
  { const C = class C { me() { return C; } }; try { C = 1; } catch (e) { say(e.name); } say(new C().me() === C); }
  for (let i = 0; i < 2; i++) {
    class C { me() { { let C = i; say(C); } return C; } static s = C.name; }
    say(new C().me() === C, C.s);
  }
  return C;
}
say(classes(2));

function classInVar() {
  var C = class C { me() { return C; } };
  const o = C;
  say(typeof C, C === o);
  C = 3;
  return typeof new o().me() + C;
}
say(classInVar(), typeof C);

console.log(log.join("|"));
