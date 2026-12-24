function branch(o, x) {
  if (x) {
    for (const k in o) {
      if (k === "z") {
        break;
      }
      out.push(k);
    }
    return;
  }
  out.push("rest");
}
function clause(o, x) {
  switch (x) {
    case 1:
      for (const k in o) {
        out.push(k);
      }
      return;
    case 2:
      out.push("two");
      return;
  }
  out.push("after");
}
function last(o) {
  for (const k in o) {
    out.push(k);
  }
}
function leaves(log) {
  let i = 0;
  if (i < 2) {
    L1: try {
      throw i;
    } finally {
      log.push("f" + i);
      break L1;
    }
  }
  for (let i = 0; i < 2; i++) {
    L2: try {
      return "never";
    } finally {
      log.push("c" + i);
      break L2;
    }
  }
  while (log.length < 5) {
    try {
      throw 1;
    } finally {
      if (log.push("w") > 4) {
        break;
      }
      continue;
    }
  }
  return log;
}
const out = [];
for (const x of [0, 1, 2]) {
  branch({ a: 1, z: 2, c: 3 }, x);
  clause({ b: 1 }, x);
}
last({ d: 1 });
print(out.join());
print(leaves([]).join());
