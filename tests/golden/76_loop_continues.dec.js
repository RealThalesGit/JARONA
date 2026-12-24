function c1(t) {
  for (let i = 0; i < 4; i++) {
    fs.push(() => i);
    if (i == t) {
      continue;
    }
    fs.push(() => i * 2);
  }
}
function c2(t) {
  for (let i = 0; i < 4; i++) {
    fs.push(() => i);
    if (i == t) {
      out.push(i);
      continue;
    }
    out.push(-i);
  }
}
function c3(t) {
  for (let i = 0; i < 4; i++) {
    fs.push(() => i);
    if (i == t) {
      out.push(i);
    } else {
      out.push(-i);
    }
  }
}
function c4(t) {
  for (let i = 0; i < 4; i++) {
    fs.push(() => i);
    switch (i) {
      case 0:
        out.push(9);
        break;
      case 1:
        continue;
      case 2:
        out.push(7);
    }
  }
}
function c5(t) {
  for (let i = 0; i < 4; i++) {
    fs.push(() => i);
    switch (i) {
      case 0:
        out.push(9);
        break;
      case 1:
        out.push(5);
        break;
      default:
        if (t) {
          out.push(7);
        }
    }
    out.push(i);
  }
}
function c6(t) {
  for (let i = 0; i < 4; i++) {
    fs.push(() => i);
    if (t) {
      if (i == 2) {
        continue;
      }
      if (i == 3) {
        out.push(1);
      }
    }
  }
}
function c7(t) {
  L1: for (let i = 0; i < 4; i++) {
    fs.push(() => i);
    for (const x of [1, 2, 3]) {
      if (x == i) {
        continue L1;
      }
      if (x == 3) {
        break;
      }
      out.push(x);
    }
  }
}
function c8(t) {
  for (let i = 0; i < 4; i++) {
    try {
      fs.push(() => i);
      if (i == 1) {
        continue;
      }
      if (i == 2) {
        throw 1;
      }
      out.push(i);
    } catch (e) {
      out.push(e);
      if (t) {
        continue;
      }
    } finally {
      out.push("f");
    }
  }
}
function c9(t) {
  for (let i = 0; i < 4; i++) {
    fs.push(() => i);
    if (i == 1) {
      if (t) {
        out.push(1);
      } else {
        out.push(2);
        continue;
      }
    } else {
      if (i == 2) {
        continue;
      }
      out.push(8);
    }
  }
}
function d1(t) {
  for (let i = 0;; i++) {
    if (i > 3) {
      break;
    }
    fs.push(() => i);
    if (i == 1) {
      continue;
    }
    if (i == 2) {
      if (t) {
        out.push(1);
      }
    } else {
      out.push(3);
    }
  }
}
function d2(t) {
  for (let i = 0; i < 4;) {
    fs.push(() => i);
    if (i == 1) {
      i += 2;
      continue;
    }
    i++;
  }
}
function d3(t) {
  for (let i = 0, j = 4; i < j; i++, j--) {
    fs.push(() => i + j);
    if (!t) {
      continue;
    }
    try {
      if (i) {
        continue;
      }
      out.push(1);
    } finally {
      out.push(2);
    }
  }
}
function d4(t) {
  for (let i = 0; i < 4; i++) {
    let q = i * 2;
    fs.push(() => i + q);
    if (q == 2) {
      continue;
    }
    let z = q;
    fs.push(() => z);
    if (z == 4) {
      out.push(z);
    }
  }
}
function d5(t) {
  let i = 0;
  while (i < 4) {
    fs.push(() => i);
    i++;
    if (i == 2) {
      continue;
    }
    out.push(i);
  }
}
var fs = [];
var out = [];
var n = 0;
for (const f of [c1, c2, c3, c4, c5, c6, c7, c8, c9, d1, d2, d3, d4, d5]) {
  for (const t of [0, 2]) {
    fs.length = out.length = 0;
    f(t);
    console.log(f.name, t, fs.map(g => g()).join(), out.join());
  }
}
