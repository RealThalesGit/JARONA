var a;
function empty(v, n) {
  while (true) {
    if (++n > 3) {
      break;
    }
    try {
      for (const k in o) {
        if (n) {
          out.push(k);
          break;
        }
      }
      try {} finally {}
      [o.x, a] = v;
    } finally {}
  }
  const odd = n;
  return (odd < odd ? a : b) + o.x;
}
function tests(n) {
  const got = [];
  while (n-- > (o.x ? 1 : 0) && (!got.length || got.length < 3)) {
    try {
      if (n === 2) {
        continue;
      }
      got.push(n);
    } finally {
      got.push("f");
    }
  }
  if (n && !(got.length > 9)) {
    return got.join();
  }
  return "none";
}
var out = [];
var o = { x: 0 };
var b = 2;
print(empty([5, 6], 0), a, out.join(), tests(6), tests(0));
