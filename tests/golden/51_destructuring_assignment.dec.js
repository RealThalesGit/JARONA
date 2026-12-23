function p(...x) {
  (typeof console === "undefined" ? print : console.log)(x.map(String).join(" "));
}
function f1(a) {
  var b = a;
  b++;
  return a + ":" + b;
}
function f2(a) {
  var b = a;
  return ++a + ":" + b;
}
function f3(a, b = a + 1) {
  b += 2;
  return a * b;
}
function f4(a, g = () => a) {
  a = 9;
  return a + ":" + typeof g();
}
function f5(a, { x, y = 3 }, b = 2) {
  var z = a;
  for (a of [7, 8]) {}
  return [a, x, y, b, z].join();
}
function f6(a, ...r) {
  var q = r;
  r = [1];
  return a + q.length + r.length;
}
function f7(a, b) {
  var g = function() {
    for (a of [5]) {}
  };
  var c = a;
  g();
  return a + ":" + b + ":" + c;
}
function f8(a, b = 1, c = b + a) {
  return a + b * c;
}
function f9(a, b) {
  return function(a, c) {
    return a - b * c;
  }(b, a);
}
function f10(a) {
  var i = 0;
  var s = a;
  for (; i < a; i++) {
    s += arguments.length + i;
  }
  return s;
}
function g1(a) {
  G = a;
}
function g2(a) {
  arr[0] = a;
  return 6;
}
function g3(a) {
  [G, arr[1]] = a;
}
function g4({ x = ob.d, ...o }, [q, , w] = [1, 2, 3]) {
  return x + q + w + Object.keys(o).length;
}
function h1(a) {
  [G] = a;
}
function h2(a) {
  ({ x: G, y: ob.y } = a);
}
function h3(a) {
  return [G, ob.z] = a;
}
function h4(a, c) {
  if (c) {
    [G] = a;
    return;
  }
  [ob.z, ...arr] = a;
}
function h5(a) {
  for (var i = 0; i < 2; i++) {
    [G, ob.q] = a;
    if (i) {
      return [ob.w] = a;
    }
  }
}
function h6(a) {
  try {
    [G, [ob.e = 4]] = a;
  } catch (e) {
    [ob.err] = ["E"];
  }
}
function h7(a) {
  throw [G] = a;
}
function k1(a, c) {
  if (c) {
    [G] = a;
  } else {
    [ob.z, ...arr] = a;
  }
  G++;
}
function k2(a, c) {
  if (c) {
    G = 0;
  } else {
    [ob.z] = a;
  }
  G++;
}
function k4(a, c) {
  if (c) {
    return 1;
  }
  [ob.z] = a;
  return 2;
}
function k5(a, c) {
  while (c--) {
    if (c == 2) {
      continue;
    }
    if (c > 5) {
      break;
    }
    ({ z: G, y: ob.y = c } = a);
    ob.n = c;
  }
  return c;
}
function k6(a, c) {
  if (c) {
    return 1;
  }
  [G, [ob.z]] = [ob.w, ob.v] = a;
  return [G, ob.w].join();
}
function k7(a, c) {
  switch (c) {
    case 1:
      [G] = a;
      break;
    case 2:
      return 9;
    default:
      [ob.z] = a;
  }
  return G + ":" + ob.z;
}
function k8(a, c) {
  if (c) {
    throw 5;
  }
  if (a.length > 2) {
    [G] = a;
    return;
  }
  ({ length: G } = a);
}
function k9(a, c) {
  if (c) {
    return [G] = a;
  }
  [ob.z] = a;
  return G;
}
function k10(a, c) {
  if (c) {
    [G] = a;
  }
  if (!c) {
    [ob.z] = a;
  }
}
p(f1(1), f2(1), f3(2), f3(2, 5), f4(1), f5(1, { x: 2 }), f6(1, 2, 3), f7(1, 2), f8(2), f8(2, 3), f9(3, 4), f10(3));
var G = 0;
var arr = [];
var ob = { d: 4 };
g1(5);
p(G);
g2(7);
g3([8, 9]);
p(G, arr, g4({ z: 1 }), g4({ x: 1 }, [5, 6, 7]));
var h8 = a => {
  [G, arr[1]] = a;
};
h1([1]);
p(G);
h2({ x: 2, y: 3 });
p(G, ob.y);
p(h3([4, 5]), G, ob.z);
h4([6], 1);
p(G);
h4([7, 8, 9], 0);
p(ob.z, arr);
p(h5([1, 2]), G, ob.q, ob.w);
h6([3, [undefined]]);
p(G, ob.e);
h6([3]);
p(ob.err);
try {
  h7([11]);
} catch (e) {
  p(e, G);
}
h8([12, 13]);
p(G, arr);
k1([21], 1);
p(G);
k1([22, 23], 0);
p(ob.z, arr);
k2([24], 1);
p(G);
k2([25], 0);
p(ob.z, G);
p(k4([26], 0), ob.z, k4([27], 1), ob.z);
p(k5({ z: 31 }, 5), G, ob.y, ob.n, k5({}, 9), G);
p(k6([32, [33]], 0), ob.z, ob.v, k6([], 1));
p(k7([34], 1), k7([35], 2), k7([36], 3));
k8([41, 42, 43], 0);
p(G);
k8([1], 0);
p(G);
try {
  k8([], 1);
} catch (e$1) {
  p(e$1);
}
p(k9([44], 1), G, k9([45], 0), ob.z);
k10([46], 1);
k10([47], 0);
p(G, ob.z);
