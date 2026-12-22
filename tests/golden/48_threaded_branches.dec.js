function select(a, b, c, d) {
  if (a ? b : c && d()) {
    return "yes";
  }
  return "no";
}
function loop(test, stop) {
  for (let i = 0; i < 2; i++) {
    try {
      if (test) {
        print("test");
        if (stop) {
          return;
        }
      } else {
        print("other");
      }
      print("joined", i);
    } finally {
      print("finally", i);
    }
  }
}
function discarded() {
  function pick() {
    return "old";
  }
  function pick() {
    return "new";
  }
  (function() {
    print("never called");
  });
  return pick();
}
print(select(false, true, false, () => {
  throw 1;
}));
print(select(false, false, true, () => 1));
loop(true, false);
loop(true, true);
loop(false, false);
print(discarded());
