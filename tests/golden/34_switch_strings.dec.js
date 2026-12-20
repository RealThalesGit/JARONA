function kind(v) {
  switch (typeof v) {
    case "number":
      if (v > 0) {
        return "pos";
      }
      return "nonpos";
    case "string":
      const l = v.length;
      return "str" + l;
    default:
      return "other";
  }
}
function find(arr, t) {
  for (let i = 0; i < arr.length; i++) {
    if (arr[i] === t) {
      return i;
    }
  }
  return -1;
}
function fizz(n) {
  const out = [];
  for (let i = 1; i <= n; i++) {
    if (i % 15 === 0) {
      out.push("FB");
    } else if (i % 3 === 0) {
      out.push("F");
    } else if (i % 5 === 0) {
      out.push("B");
    } else {
      out.push(i);
    }
  }
  return out.join(" ");
}
console.log(kind(1), kind(-1), kind("ab"), kind(null));
console.log(find([5, 6, 7], 6), find([], 1));
console.log(fizz(15));
