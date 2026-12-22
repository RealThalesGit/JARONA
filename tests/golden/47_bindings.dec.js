function collect(first, count = 2, ...items) {
  const { length } = items;
  return [first, count, length, items.join("/")].join(":");
}
function choose(used) {
  for (let i = 1;; i++) {
    const key = "item" + i;
    if (!(key in used)) {
      return key;
    }
  }
}
function dispatch(values) {
  let total = 0;
  for (const row of values) {
    let i = 0;
    while (true) {
      switch (row[i++]) {
        case "a":
          total++;
          continue;
        case "b":
          total += 3;
          continue;
      }
      break;
    }
  }
  return total;
}
const key = "score";
const _computed_field_0 = key;
const _static_computed_field_0 = key + "Count";
class Box {
  [_computed_field_0] = () => 12;
  static [_static_computed_field_0] = 3;
}
print(collect.length, collect("a", undefined, 7, 8), choose({ item1: true, item2: true }));
print(dispatch(["ab", "ba"]), new Box().score(), Box.scoreCount);
