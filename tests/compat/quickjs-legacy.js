// Compiled with the stock qjsc -c from each release named by the .bin files.
function* values(xs) {
  yield* xs;
  yield 9;
}
function collect(xs) {
  const readers = [];
  for (let i = 0; i < xs.length; i++) {
    readers.push(() => xs[i]);
  }
  return readers.map(read => read());
}
const data = collect([1, 2, 3]);
console.log([...values(data)].join(","), typeof missingGlobal === "undefined");
