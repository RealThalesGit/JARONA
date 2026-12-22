function p(...x) {
  (typeof console === "undefined" ? print : console.log)(x.map(String).join(" "));
}
function f1(v) {
  let r = [];
  for (let i = 0;; i++) {
    let n = v.length;
    if (i >= n) {
      break;
    }
    if (i === 1) {
      continue;
    }
    let s = v[i];
    if (s === null) {
      continue;
    }
    r.push(s);
    let m = v.length;
    if (i >= m) {
      break;
    }
    let c = v[i];
    if (c === 5) {
      continue;
    }
    r.push(-c);
  }
  return r;
}
function f2(v, w) {
  let i = 0;
  let da;
  while (true) {
    let n = v.length;
    if (i >= n) {
      break;
    }
    let mc = v[i];
    i++;
    if (mc === null) {
      continue;
    }
    let r = mc * 2;
    if (r !== w) {
      da = r;
      break;
    }
  }
  return da;
}
function f3(v, w) {
  let i = 0;
  let da;
  while (true) {
    let n = v.length;
    if (i >= n) {
      break;
    }
    let mc = v[i];
    i++;
    if (mc === null) {
      continue;
    }
    let tf = mc * 2;
    if (tf != w) {
      da = tf;
      break;
    }
  }
  return da;
}
function f4(v, w) {
  let da;
  for (let i = 0;; i++) {
    let n = v.length;
    if (i >= n) {
      break;
    }
    let mc = v[i];
    if (mc === null) {
      continue;
    }
    let tf = mc * 2;
    if (tf != w) {
      da = tf;
      break;
    }
  }
  return da;
}
function f5(v) {
  let out = 0;
  for (let i = 0;; i++) {
    let n = v.length;
    if (i >= n) {
      break;
    }
    if (v[i] === null) {
      continue;
    }
    out += v[i];
  }
  let z = out + 1;
  return z;
}
function f6(v) {
  let i = 0;
  let da;
  while (true) {
    let n = v.length;
    if (i >= n) {
      break;
    }
    let mc = v[i];
    i++;
    if (mc !== null && mc > 2) {
      da = mc;
      break;
    }
  }
  return da;
}
function g1(v) {
  let i = 0;
  while (true) {
    let m = v[i];
    i++;
    if (m === null) {
      continue;
    }
    let r = m * 2;
    if (r > 4) {
      v.push(r);
      return r;
    }
  }
}
function g2(v) {
  let i = 0;
  let d;
  while (true) {
    let m = v[i];
    i++;
    let r = m * 2;
    if (r > 4) {
      d = r + m;
      break;
    }
  }
  return d;
}
function g3(v) {
  let t = 0;
  for (let i = 0;; i++) {
    if (i > 3) {
      break;
    }
    for (let j = 0; j < 3; j++) {
      if (j !== i) {
        t += j * i;
      }
    }
  }
  return t;
}
function g4(v) {
  let t = 0;
  for (let i = 0;; i++) {
    try {
      if (i > 3) {
        break;
      }
      if (i === 1) {
        continue;
      }
      t += i;
    } catch (e) {
      t = -1;
    } finally {
      t += 10;
    }
  }
  return t;
}
function g5(v) {
  let fs = [];
  for (let i = 0;; i++) {
    if (i === 1) {
      continue;
    }
    let k = i * 2;
    fs.push(() => i + k);
    if (i > 3) {
      let q = k;
      fs.push(() => q);
      break;
    }
  }
  return fs.map(f => f());
}
function g6(v) {
  let s = "";
  var i = 0;
  for (;; i += 2) {
    switch (i) {
      case 0:
        continue;
      case 2:
        s += "b";
        break;
      case 4:
        s += "c";
        continue;
      default:
        s += i;
    }
    if (i > 7) {
      if (v) {
        s += "V";
        break;
      }
      s += "N";
      break;
    }
    s += ";";
  }
  return s;
}
function g7(v) {
  let s = 0;
  L1: for (let i = 0;; i++) {
    for (let j = 0;; j++) {
      if (j > i) {
        break;
      }
      if (i + j > 6) {
        s += 100;
        break L1;
      }
      if (j === 2) {
        continue;
      }
      s += j;
    }
  }
  return s;
}
function g8(v) {
  for (let i = 0;; i++) {
    if (v[i] === 7) {
      return i;
    }
    if (i > 9) {
      break;
    }
  }
  return -1;
}
function g9(v) {
  let i = 0;
  let s = 0;
  while (true) {
    let q = v[i++];
    if (q === undefined) {
      s = -s;
      break;
    }
    if (q === null) {
      s += 50;
      continue;
    }
    if (q > 3) {
      s += q;
      continue;
    }
    let z = q + 1;
    if (z == 3) {
      for (const w of v) {
        s += w;
      }
      s *= z;
      break;
    }
  }
  return s;
}
function h1(v) {
  let i = 0;
  let s = 0;
  do {
    let q = v[i++];
    if (q !== null) {
      if (q === 5) {
        s += 1000;
        break;
      }
      s += q;
    }
  } while (i < v.length);
  return s;
}
function h2(v) {
  let r = 0;
  if (v) {
    for (let i = 0;; i++) {
      let a = i * v;
      if (a > 10) {
        r = a;
        break;
      }
      if (a % 2) {
        continue;
      }
      r++;
    }
  } else {
    r = -1;
  }
  return r;
}
function h3(v) {
  let r = 0;
  for (let i = 0, k = 9;; i++, k--) {
    if (i >= k) {
      break;
    }
    r += k;
  }
  return r;
}
function h4() {
  let n = 0;
  while (true) {
    n++;
    if (n < 5) {
      continue;
    }
    let y = n * n;
    if (y > 40) {
      n = y;
      break;
    }
  }
  return n;
}
function i1(v, w) {
  for (let i = 0; i < 3; i++) {
    switch (v | 0) {
      case 4:
        continue;
    }
    if (w <= v) {
      break;
    }
  }
  [v, w] = [w, v];
  return v;
}
function i2(v) {
  let i = 0;
  let n = 0;
  while (i < 9 && !(i > v)) {
    i++;
  }
  for (; n < 9; n += 2) {
    if (n > v) {
      break;
    }
  }
  return i + ":" + n;
}
p(f1([1, 2, null, 5, 7]), f2([null, 1, 2], 2), f2([], 1), f3([null, 1, 2], 2), f3([1], 2), f4([null, 1, 2], 2), f4([1], 2), f5([1, null, 3]), f6([1, null, 3]), f6([1]));
p(g1([1, null, 4]), g2([1, 2, 3]), g3(), g4(), g5(), g6(0), g6(1), g7(), g8([1, 7]), g8([]), g9([1, null, 5]), g9([1, null, 2, 3]), h1([1, null, 2]), h1([null, 5, 1]), h2(3), h2(4), h2(0), h3(), h4());
p(i1(4, 1), i1(1, 1), i2(3));
