function select(a, b, c, d) {
  return (a ? b : (c && d())) ? "yes" : "no";
}
function loop(test, stop) {
  for (let i = 0; i < 2; i++) {
    try {
      if (test) {
        print("test");
        if (stop) break;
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
  (function () { print("never called"); });
  function pick() { return "old"; }
  function pick() { return "new"; }
  return pick();
}
print(select(false, true, false, () => { throw 1; }));
print(select(false, false, true, () => 1));
loop(true, false);
loop(true, true);
loop(false, false);
print(discarded());
