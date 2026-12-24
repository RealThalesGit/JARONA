// `return` right after a loop: QuickJS leaves out part of the loop's end.
const out = [];
function branch(o, x) {
  if (x) {
    for (const k in o) {
      if (k === "z") break;
      out.push(k);
    }
    return;
  }
  out.push("rest");
}
function clause(o, x) {
  switch (x) {
    case 1:
      for (const k in o) out.push(k);
      return;
    case 2:
      out.push("two");
      return;
  }
  out.push("after");
}
function last(o) {
  for (const k in o) out.push(k);
}
for (const x of [0, 1, 2]) {
  branch({ a: 1, z: 2, c: 3 }, x);
  clause({ b: 1 }, x);
}
last({ d: 1 });
print(out.join());
// `finally` that always leaves: it replaces what was thrown or returned.
function leaves(log) {
  for (let i = 0; i < 2; i++) {
    try {
      throw i;
    } finally {
      log.push("f" + i);
      break;
    }
  }
  for (let i = 0; i < 2; i++) {
    try {
      return "never";
    } finally {
      log.push("c" + i);
      continue;
    }
  }
  while (log.length < 5) {
    try {
      throw 1;
    } finally {
      if (log.push("w") > 4) break;
      else continue;
    }
  }
  return log;
}
print(leaves([]).join());
