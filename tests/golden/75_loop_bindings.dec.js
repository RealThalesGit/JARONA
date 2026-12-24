function stepInBody() {
  for (let i = 0; i < 3;) {
    fs.push(() => i);
    i++;
  }
}
function shared() {
  let x = 0;
  for (; x < 3; x++) {
    fs.push(() => x);
  }
}
function sharedWhile() {
  let x = 0;
  for (; x < 3; x++) {
    fs.push(() => x);
  }
}
function twoSteps() {
  for (let i = 0; i < 6; i++) {
    fs.push(() => i);
    i++;
  }
}
function noUpdate() {
  for (let i = 0;;) {
    fs.push(() => i);
    if (++i > 2) {
      break;
    }
  }
}
function two() {
  for (let i = 0, j = 9; i < 3; i++, j--) {
    fs.push(() => i + j);
  }
}
function twoOneInBody() {
  for (let i = 0, j = 9; i < 3; i++) {
    fs.push(() => i + j);
    j--;
  }
}
function sharedNoTest() {
  let x = 0;
  for (;; x++) {
    if (x > 2) {
      break;
    }
    fs.push(() => x);
  }
}
function sharedAndNot() {
  let y = 5;
  for (let i = 0; i < 3; i++, y++) {
    fs.push(() => i + y);
  }
}
function sharedEndless() {
  let y = 5;
  while (true) {
    fs.push(() => y);
    y++;
    if (y > 7) {
      break;
    }
  }
}
function object() {
  for (let i = { v: 0 }; i.v < 3; i = { v: i.v + 1 }) {
    fs.push(() => i.v);
  }
}
function otherUpdate() {
  for (let i = 0; i < 3; n++) {
    fs.push(() => i);
    i++;
  }
}
function nested(v) {
  let g = 0;
  for (let i = 0, j = 5;; i++, j--) {
    if (++g > 3) {
      out.push("g");
      break;
    }
    let h = 0;
    for (let k = 0;; k++) {
      if (++h > 3) {
        break;
      }
      fs.push(() => k);
      if ((i && v) <= "s") {
        out.push(j);
        break;
      }
    }
  }
  try {} finally {
    out.push(v + `k${v}`);
  }
}
function exits(t) {
  try {
    out.push(1);
  } finally {
    for (let i = 0; i < 3; i++) {
      fs.push(() => i);
      let c = t === i ? t = i : t;
      if (!c) {
        if (n != i) {
          n;
        } else {
          t;
        }
        const z = function* () {
          return yield* [1, n];
        }().next().value;
        break;
      }
    }
  }
}
var fs = [];
var out = [];
var n = 0;
for (const f of [stepInBody, shared, sharedWhile, twoSteps, noUpdate, two, twoOneInBody, sharedNoTest, sharedAndNot, sharedEndless, object, otherUpdate, nested, exits]) {
  fs.length = out.length = 0;
  f("a");
  console.log(f.name, fs.map(g => g()).join(), out.join());
}
