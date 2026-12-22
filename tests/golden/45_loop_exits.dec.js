function nestedExits(n, next) {
  let i = 0;
  do {
    if (++i > 3) {
      break;
    }
    try {
      if (!next) {
        print(i);
      }
    } finally {
      print("finally", i);
    }
    if (!(n ?? 1)) {
      break;
    }
  } while (next);
  return i;
}
function stop(n) {
  while (n--) {
    try {
      print(n);
    } finally {
      break;
    }
  }
  try {
    return n;
  } finally {
    print("done");
  }
}
function evaluate(a, b, c) {
  if (a ?? (b && c)) {
    print("taken");
  } else {
    print("skipped");
  }
  return b | (c += b++);
}
print(nestedExits(null, true), nestedExits(0, false), stop(3));
print(evaluate(1, 2, 2), evaluate(null, 0, 2));
