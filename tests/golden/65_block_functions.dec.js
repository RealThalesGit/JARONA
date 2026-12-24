function one(x) {
  if (x) {
    function f(a) {
      return a + 1;
    }
    log(f(x));
  }
  log(typeof f);
}
function two(x) {
  if (x) {
    log(g(1));
    function g(a) {
      return a * 2;
    }
  }
  return typeof g;
}
function three(x) {
  for (let i = 0; i < 2; i++) {
    if (i) {
      continue;
    }
    function h() {
      return i;
    }
    log(h());
  }
  log(h());
}
function four(x) {
  switch (x) {
    case 1:
      function k() {
        return "k";
      }
    case 2:
      log(typeof k);
  }
  log(typeof k);
}
function five(x) {
  "use strict";
  if (x) {
    function s$1() {
      return 1;
    }
    log(s$1());
  }
  log(typeof s);
}
function six(x) {
  try {
    function t() {
      return t.length;
    }
    log(t());
  } catch (e) {}
  return t();
}
function seven(x) {
  if (x) {
    function f() {
      return "a";
    }
    log(f());
  } else {
    function f() {
      return "b";
    }
    log(f());
  }
  return f();
}
function eight(x) {
  var f = 5;
  if (x) {
    function f() {
      return "a";
    }
  }
  return typeof f;
}
function nine() {
  var r = [];
  for (const i of [1, 2]) {
    function f() {
      return i;
    }
    r.push(f);
  }
  return r.map(g => g()).join() + f();
}
function ten(f) {
  function f$1() {
    return 1;
  }
  return typeof f;
}
function eleven() {
  let f$1 = 1;
  function f$2() {
    return 2;
  }
  log(f$2());
  log(f$1);
  return typeof f;
}
function twelve() {
  function f() {
    return "v";
  }
  var f$1 = function f() {
    return "v";
  };
  f = 4;
  log(typeof f);
  return typeof f$1;
}
function thirteen(x) {
  function f() {
    return f.n;
  }
  var f$1 = function() {
    return f.n;
  };
  f.n = 3;
  let f$2 = 8;
  x += f$2;
  return f$1() + x;
}
function strict1() {
  "use strict";
  return this === undefined;
}
function strict2() {
  "use strict";
  try {
    nope = 1;
    return "no error";
  } catch (e) {
    return e.name;
  }
}
function sloppy() {
  return typeof this;
}
function table(a) {
  a.push(7);
  var o = { x: 1 };
  return [a.length + -3, -1, o.x, 2.5 * -1, (0).toString(), false, null, `${"x"}${1}`, "x".length].join();
}
function changed() {
  const U = [0, 1, "length", 7, "push", "x", -3, null];
  U[1]++;
  return [U[1], U[0], U[2], U[3], U[4], U[5], U[6], U[7], U[1]].join();
}
function clauses(n) {
  var s = 1;
  var r = "";
  while (s) {
    switch (s) {
      case 1:
        r += typeof f$1;
        s = n;
        break;
      case 2:
        function f() {
          return 1;
        }
        var f$1 = function f() {
          return 1;
        };
        r += f();
        s = 3;
        break;
      case 3:
        r += typeof f$1;
        s = 0;
    }
  }
  return r;
}
var log = typeof console === "undefined" ? print : console.log;
var strict3 = function() {
  "use strict";
  return function() {
    return typeof this;
  }();
};
class K {
  constructor() {
    this.z = 1;
  }
  m() {
    var f = function() {
      return this;
    };
    return f() === undefined;
  }
}
var o = {
  m() {
    "use strict";
    return this;
  },
  n: () => {
    "use strict";
    return function() {
      return this;
    }();
  }
};
const T = [0, 1, "length", 7, "push", "x", -3, null, false, 2.5];
one(1);
one(0);
log(clauses(2), clauses(3));
log(two(1), two(0));
three();
four(1);
four(2);
four(3);
five(1);
log(six());
log(seven(1), seven(0), eight(0), eight(1), nine(), ten(1), eleven(), twelve(), thirteen(1));
log(strict1(), strict2(), strict3(), sloppy(), new K().m(), new K().z, (0, o.m)(), o.n());
log(table([1]), changed());
