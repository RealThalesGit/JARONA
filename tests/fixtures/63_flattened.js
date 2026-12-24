// Statements in a scrambled order, in the forms obfuscators give them, and
// what looks like them but has to stay.
function withLet(log, a) {
  let state = 811111;
  while (state !== 744444) {
    switch (state) {
      case 733333:
        log.push("end");
        state = 744444;
        break;
      case 811111:
        log.push("start");
        state = a ? 722222 : 755555;
        break;
      case 755555:
        log.push("no");
        state = 733333;
        break;
      case 722222:
        log.push("yes");
        state = 733333;
        break;
    }
  }
  return log;
}
function guarded(log) {
  var s = 811111;
  while (true) switch (s) {
    case 811111: log.push(1); s = 722222; break;
    case 722222:
      try {
        log.push(2);
        if (log.length > 1) throw new Error("x");
      } catch (e) {
        log.push(e.message);
      } finally {
        log.push(3);
      }
      s = 733333;
      break;
    case 733333: return log;
  }
}
function nested(log) {
  const order = "1|2|0".split("|");
  let i = 0;
  while (true) {
    switch (order[i++]) {
      case "0":
        log.push("last");
        continue;
      case "1":
        log.push("first");
        continue;
      case "2": {
        const inner = "1|0".split("|");
        let k = 0;
        for (;;) {
          switch (inner[k++]) {
            case "0": log.push("b"); continue;
            case "1": log.push("a"); continue;
          }
          break;
        }
        continue;
      }
    }
    break;
  }
  return log;
}
function items(log, a) {
  for (let i = 0; i < a; i++) {
    var order = "2|0|1".split("|"), n = 0;
    while (true) {
      var item = order[n++];
      if (item === "0") {
        if (i) continue;
        log.push("zero");
      } else if (item === "1") {
        log.push("one");
      } else {
        if (item !== "2") break;
        log.push("two");
      }
    }
  }
  return log;
}
// (the state comes from outside)
function machine(input) {
  let state = 100001;
  const seen = [];
  for (const c of input) {
    switch (state) {
      case 100001: state = c === "a" ? 100002 : 100001; break;
      case 100002: state = c === "b" ? 100003 : 100001; break;
      case 100003: state = 100001; break;
    }
    seen.push(state - 100000);
  }
  return seen;
}
// (a function reads the state)
function shared(log) {
  let state = 811111;
  const show = () => log.push(state);
  while (state !== 733333) {
    switch (state) {
      case 811111: show(); state = 722222; break;
      case 722222: show(); state = 733333; break;
    }
  }
  return log;
}
print(withLet([], 1).join(), withLet([], 0).join());
print(guarded([]).join());
print(nested([]).join());
print(items([], 2).join());
print(machine("aabxab").join(), shared([]).join());
