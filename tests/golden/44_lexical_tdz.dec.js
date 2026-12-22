function loopGuard(n) {
  let counter$1 = 0;
  for (let i = 0; i < n; i++) {
    if (++counter > 6) {
      break;
    }
    let counter = 0;
  }
  return counter$1;
}
function caseGuard(n) {
  switch (n) {
    case 2:
      if (++value > 6) {
        break;
      }
      let value = 0;
  }
}
for (const run of [loopGuard, caseGuard]) {
  try {
    run(2);
  } catch (e) {
    print(String(e));
  }
}
