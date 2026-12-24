// `o[k] += v` and the like.  The object and the key of an update are evaluated once.
var log = typeof console !== "undefined" ? console.log : print;
var calls = 0, box = { k: 1, z: null, list: [1, 2, 3], in: { k: 2 } };
function key() { calls++; return "k"; }
function get() { calls++; return box; }
function updateKey(x) { box[key()] += x; get().k -= x; return get().in[key()] *= x; }
function updateIndex(x) { let i = 0; box.list[i++] += x; box.list[box.list.length - 1] |= x; return i; }
function updateLogical(x) { box[key()] &&= x; get()[key()] ||= x; get().z ??= x; return get()[key()] ||= x + 1; }
function returnField(x) { return get().z ??= x; }
function notAnUpdate(x) { box[key()] = box[key()] + x; get().k = get().k - x; }
class Counter { #n = 1; me() { calls++; return this; } add(x) { this.me().#n += x; return this.me().#n++ + this.#n; } }
for (const f of [updateKey, updateIndex, updateLogical, returnField, notAnUpdate, (x) => new Counter().add(x)]) {
  for (const x of [0, 2]) log(f(x), calls, JSON.stringify(box));
}
