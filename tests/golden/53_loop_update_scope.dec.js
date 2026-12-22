function p(...x) {
  (typeof console === "undefined" ? print : console.log)(x.map(String).join(" "));
}
function a1() {
  let u = undefined;
  for (let i = 0; i < 2; i++) {
    let w = undefined;
    if (i) {
      w = i;
    }
    u = w;
  }
  return u;
}
function a2() {
  let u = undefined;
  let i = 0;
  while (i < 3) {
    const w = i * 2;
    if (w == 2) {
      i += 2;
    } else {
      u = w;
      i++;
    }
  }
  return u;
}
function a3() {
  let u = undefined;
  var i = 0;
  for (; i < 2; i++) {
    let w = i;
    if (i) {
      w = 7;
    }
    u = w;
  }
  return u;
}
function a4() {
  let i = 0;
  let n = 0;
  while (i < 9) {
    const w = i + 1;
    n++;
    i += w;
  }
  return n + ":" + i;
}
function a5(x) {
  let u = undefined;
  for (let i = 0; i < 6; i++) {
    let w = i;
    switch (i) {
      case 1:
        continue;
      case 3:
        w = 30;
        break;
      default:
        if (x) {
          w++;
        }
    }
    u = [u, w].join();
  }
  return u;
}
function a6() {
  let u = 0;
  for (let i = 0; i < 4; i++) {
    const f = () => i * 2;
    try {
      if (i == 2) {
        continue;
      }
    } finally {
      u++;
    }
    u += f();
  }
  return u;
}
function a7() {
  let u = 0;
  for (let i = 0; i < 4; i++) {
    if (i != 1) {
      let K$1 = class K {
        g() {
          return i;
        }
      };
      if (i == 2) {
        u += 100;
      }
      u += new K$1().g();
    }
  }
  return u;
}
p(a1(), a2(), a3(), a4(), a5(0), a5(1), a6(), a7());
