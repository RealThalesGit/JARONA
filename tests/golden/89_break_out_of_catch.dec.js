function L(x) {
  console.log(x);
  return x;
}
function f(c) {
  while (true) {
    try {
      throw { m: c };
    } catch ({ m }) {
      L("a");
      L1: try {
        throw 1;
      } catch (e) {
        if (L(c) > 0) {
          if (L(++c) > 2) {
            break L1;
          }
          if (L(c++) > 3) {
            break L1;
          }
        }
        L("z");
      }
      L("k");
    }
    if (L(c++) > 3) {
      break;
    }
  }
  return L("end");
}
console.log(f(0), f(2), f(5));
