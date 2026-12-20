/* object literal features: shorthand, methods, accessors, computed, proto */
const x = 1, y = 2;
const k = "dyn";
const o = {
  x, y,
  [k + "1"]: 3,
  "quoted-key": 4,
  method(a) { return a + this.x; },
  get sum() { return this.x + this.y; },
  set sum(v) { this.x = v; },
  nested: { deep: [1, { z: true }] },
};
console.log(o.dyn1, o["quoted-key"], o.method(5), o.sum);
o.sum = 10;
console.log(o.x, o.nested.deep[1].z, Object.keys(o).length);
const arr = [1, , 3];
console.log(arr.length, 1 in arr);
const m = new Map([[1, "a"]]);
console.log(m.get(1), new Date(0).getTime());
