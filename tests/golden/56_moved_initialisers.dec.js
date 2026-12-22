function p(...x) {
  (typeof console === "undefined" ? print : console.log)(x.map(String).join(" "));
}
function clause(v, a) {
  let s = "";
  switch (v) {
    case 0:
      let [x, ...y] = a;
      s += y;
      break;
    case 1:
      let [x$1, ...y$1] = a;
      break;
    case 2:
      let { length, ...o } = a;
      s += length;
    default:
      s += "d";
  }
  return s;
}
function branch(v, a) {
  let s = 0;
  for (const i of a) {
    if (i > v) {
      s += i;
      let { length, ...o } = a;
    } else {
      return s + ":" + i;
    }
    s += 10;
  }
  return s;
}
function leave(a) {
  let n = 0;
  for (let i = 0;; i++) {
    n++;
    if (a[i] > 2) {
      break;
    }
  }
  let { length = n, ...o } = a;
  return n;
}
function swap(a, b, f) {
  if (a == b) {
    return f(b);
  }
  [b, a] = [a, b];
  if (a > b) {
    return f(a);
  }
  return [a, b];
}
function swapLoop(o, f) {
  let n = 0;
  let a = 1;
  while (true) {
    if (++n > 3) {
      break;
    }
    if (a == 9) {
      return f(a);
    }
    [o.x, a] = [a, o.x];
  }
  return a + n;
}
function skip(a) {
  let n = 0;
  for (const i of a) {
    switch (i) {
      case 4:
        continue;
    }
    let { length, ...o } = a;
    n += length;
  }
  return n;
}
function defaults(v) {
  let w = v;
  const f = (u = w = 4, { x: z = 3 } = {}) => [u, z];
  return [f(), w, f.length];
}
function fin(v, g) {
  try {
    switch (v) {
      case 2:
        g.push(2);
        break;
      case 4:
        return 5;
    }
    g.push("end");
  } finally {
    g.push("f");
  }
  return 0;
}
function finLoop(a, g) {
  try {
    while (a.length && g) {
      if (a.pop() === 1) {
        return a.length;
      }
    }
  } finally {
    g.push("x");
  }
  return -1;
}
function fresh() {
  const fs = [];
  for (let i = 0, j = 5;; i++, j--) {
    if (i > 2) {
      break;
    }
    fs.push(() => i + j);
  }
  for (let k = 0; k < 2; k++) {
    if (fs.length > 9) {
      break;
    }
    fs.push(() => k);
  }
  return fs.map(f => f());
}
const g = [];
const id = x => x;
p(clause(0, [1, 2, 3]), clause(1, [1]), clause(2, [1, 2]), clause(3, []), branch(1, [2, 3, 1]), branch(0, [1, 2]), leave([1, 2, 3, 4]));
p(swap(1, 1, id), swap(1, 2, id), swap(2, 1, id), swapLoop({ x: 5 }, id), swapLoop({ x: 9 }, id), skip([4, 1]), defaults(1));
p(fin(2, g), fin(4, g), fin(7, g), finLoop([1, 2], g), finLoop([3], g), g, fresh());
