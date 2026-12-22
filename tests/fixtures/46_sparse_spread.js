// Keep holes distinct from explicit undefined and evaluate the elements once.
function sparse(xs) {
  let n = 1;
  const a = [,, n++, ,];
  const b = [, ...xs, n++, , n++, , ...xs, ,];
  const c = [...xs, n++, n++, ,];
  for (const items of [a, b, c, [,,], [...xs,,]]) {
    console.log(items.length, Object.keys(items).join(","), JSON.stringify(items));
  }
  console.log(n);
}
sparse([undefined, 7]);
