function p(..._arg0) {
  (typeof console === "undefined" ? print : console.log)(_arg0.map(String).join(" "));
}
function f1(_arg0) {
  _loc1 = _arg0;
  _loc1++;
  return _arg0 + ":" + _loc1;
}
function f2(_arg0) {
  _loc1 = _arg0;
  return ++_arg0 + ":" + _loc1;
}
function f3(_arg0, _arg1) {
  _loc2 = _arg0;
  _loc3 = _arg1 === undefined ? _arg1 = _loc2 + 1 : _arg1;
  _arg1 += 2;
  return _arg0 * _arg1;
}
function f4(_arg0, _arg1) {
  _loc2 = _arg0;
  _loc3 = _arg1 === undefined ? _arg1 = () => a : _arg1;
  _arg0 = 9;
  return _arg0 + ":" + typeof _arg1();
}
function f5(_arg0, _arg1, _arg2) {
  _loc3 = _arg0;
  ({ x: _loc4, y: _loc5 = 3 } = _arg1);
  _loc6 = _arg2 === undefined ? _arg2 = 2 : _arg2;
  _loc7 = _loc5;
  _loc8 = _loc4;
  _loc9 = _arg0;
  for (_arg0 of [7, 8]) {}
  return [_arg0, _loc8, _loc7, _arg2, _loc9].join();
}
function f6(_arg0, ..._arg1) {
  _loc2 = _arg1;
  _arg1 = [1];
  return _arg0 + _loc2.length + _arg1.length;
}
function f7(_arg0, _arg1) {
  _loc2 = function() {
    for (a of [5]) {}
  };
  _loc3 = _arg0;
  _loc2();
  return _arg0 + ":" + _arg1 + ":" + _loc3;
}
function f8(_arg0, _arg1, _arg2) {
  _loc3 = _arg0;
  _loc4 = _arg1 === undefined ? _arg1 = 1 : _arg1;
  _loc5 = _arg2 === undefined ? _arg2 = _loc4 + _loc3 : _arg2;
  return _arg0 + _arg1 * _arg2;
}
function f9(_arg0, _arg1) {
  return function(_arg0, _arg1) {
    return _arg0 - _ref12_0 * _arg1;
  }(_arg1, _arg0);
}
function f10(_arg0) {
  _loc3 = arguments;
  _loc1 = 0;
  _loc2 = _arg0;
  for (; _loc1 < _arg0; _loc1++) {
    _loc2 += _loc3.length + _loc1;
  }
  return _loc2;
}
function g1(_arg0) {
  G = _arg0;
}
function g2(_arg0) {
  arr[0] = _arg0;
  return 6;
}
function g3(_arg0) {
  [G, arr[1]] = _arg0;
}
function g4(_arg0, _arg1) {
  ({ x: _loc2 = ob.d, ..._loc3 } = _arg0);
  [_loc4, , _loc5] = _arg1 === undefined ? [1, 2, 3] : _arg1;
  _loc6 = _loc5;
  _loc7 = _loc4;
  _loc8 = _loc3;
  _loc9 = _loc2;
  return _loc9 + _loc7 + _loc6 + Object.keys(_loc8).length;
}
function h1(_arg0) {
  [G] = _arg0;
}
function h2(_arg0) {
  ({ x: G, y: ob.y } = _arg0);
}
function h3(_arg0) {
  return [G, ob.z] = _arg0;
}
function h4(_arg0, _arg1) {
  if (_arg1) {
    [G] = _arg0;
    return;
  }
  [ob.z, ...arr] = _arg0;
}
function h5(_arg0) {
  _loc1 = 0;
  for (; _loc1 < 2; _loc1++) {
    [G, ob.q] = _arg0;
    if (_loc1) {
      return [ob.w] = _arg0;
    }
  }
}
function h6(_arg0) {
  try {
    [G, [ob.e = 4]] = _arg0;
  } catch (_loc1) {
    [ob.err] = ["E"];
  }
}
function h7(_arg0) {
  throw [G] = _arg0;
}
function k1(_arg0, _arg1) {
  if (_arg1) {
    [G] = _arg0;
  } else {
    [ob.z, ...arr] = _arg0;
  }
  G++;
}
function k2(_arg0, _arg1) {
  if (_arg1) {
    G = 0;
  } else {
    [ob.z] = _arg0;
  }
  G++;
}
function k4(_arg0, _arg1) {
  if (_arg1) {
    return 1;
  }
  [ob.z] = _arg0;
  return 2;
}
function k5(_arg0, _arg1) {
  while (_arg1--) {
    if (_arg1 == 2) {
      continue;
    }
    if (_arg1 > 5) {
      break;
    }
    ({ z: G, y: ob.y = _arg1 } = _arg0);
    ob.n = _arg1;
  }
  return _arg1;
}
function k6(_arg0, _arg1) {
  if (_arg1) {
    return 1;
  }
  [G, [ob.z]] = [ob.w, ob.v] = _arg0;
  return [G, ob.w].join();
}
function k7(_arg0, _arg1) {
  switch (_arg1) {
    case 1:
      [G] = _arg0;
      break;
    case 2:
      return 9;
    default:
      [ob.z] = _arg0;
  }
  return G + ":" + ob.z;
}
function k8(_arg0, _arg1) {
  if (_arg1) {
    throw 5;
  }
  if (_arg0.length > 2) {
    [G] = _arg0;
    return;
  }
  ({ length: G } = _arg0);
}
function k9(_arg0, _arg1) {
  if (_arg1) {
    return [G] = _arg0;
  }
  [ob.z] = _arg0;
  return G;
}
function k10(_arg0, _arg1) {
  _arg1 && ([G] = _arg0);
  if (!_arg1) {
    [ob.z] = _arg0;
  }
}
_loc0 = "use strip";
_loc0 = p(f1(1), f2(1), f3(2), f3(2, 5), f4(1), f5(1, { x: 2 }), f6(1, 2, 3), f7(1, 2), f8(2), f8(2, 3), f9(3, 4), f10(3));
var G = 0;
var arr = [];
var ob = { d: 4 };
_loc0 = g1(5);
_loc0 = p(G);
_loc0 = g2(7);
_loc0 = g3([8, 9]);
_loc0 = p(G, arr, g4({ z: 1 }), g4({ x: 1 }, [5, 6, 7]));
var h8 = _arg0 => {
  [G, arr[1]] = _arg0;
};
_loc0 = h1([1]);
_loc0 = p(G);
_loc0 = h2({ x: 2, y: 3 });
_loc0 = p(G, ob.y);
_loc0 = p(h3([4, 5]), G, ob.z);
_loc0 = h4([6], 1);
_loc0 = p(G);
_loc0 = h4([7, 8, 9], 0);
_loc0 = p(ob.z, arr);
_loc0 = p(h5([1, 2]), G, ob.q, ob.w);
_loc0 = h6([3, [undefined]]);
_loc0 = p(G, ob.e);
_loc0 = h6([3]);
_loc0 = p(ob.err);
_loc0 = undefined;
try {
  _loc0 = h7([11]);
} catch (_loc1) {
  _loc0 = p(_loc1, G);
}
_loc0 = h8([12, 13]);
_loc0 = p(G, arr);
_loc0 = k1([21], 1);
_loc0 = p(G);
_loc0 = k1([22, 23], 0);
_loc0 = p(ob.z, arr);
_loc0 = k2([24], 1);
_loc0 = p(G);
_loc0 = k2([25], 0);
_loc0 = p(ob.z, G);
_loc0 = p(k4([26], 0), ob.z, k4([27], 1), ob.z);
_loc0 = p(k5({ z: 31 }, 5), G, ob.y, ob.n, k5({}, 9), G);
_loc0 = p(k6([32, [33]], 0), ob.z, ob.v, k6([], 1));
_loc0 = p(k7([34], 1), k7([35], 2), k7([36], 3));
_loc0 = k8([41, 42, 43], 0);
_loc0 = p(G);
_loc0 = k8([1], 0);
_loc0 = p(G);
_loc0 = undefined;
try {
  _loc0 = k8([], 1);
} catch (_loc2) {
  _loc0 = p(_loc2);
}
_loc0 = p(k9([44], 1), G, k9([45], 0), ob.z);
_loc0 = k10([46], 1);
_loc0 = k10([47], 0);
_loc0 = p(G, ob.z);
