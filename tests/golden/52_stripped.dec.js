function p(..._arg1_0) {
  (typeof console === "undefined" ? print : console.log)(_arg1_0.map(String).join(" "));
}
function f1(_arg2_0) {
  var _v2_0 = _arg2_0;
  _v2_0++;
  return _arg2_0 + ":" + _v2_0;
}
function f2(_arg3_0) {
  var _v3_0 = _arg3_0;
  return ++_arg3_0 + ":" + _v3_0;
}
function f3(_arg4_0, _arg4_1 = _arg4_0 + 1) {
  _arg4_1 += 2;
  return _arg4_0 * _arg4_1;
}
function f4(_arg6_0, _arg6_1 = () => _arg6_0) {
  _arg6_0 = 9;
  return _arg6_0 + ":" + typeof _arg6_1();
}
function f5(_arg7_0, { x: _v7_1, y: _v7_2 = 3 }, _arg7_2 = 2) {
  var _v7_4 = _v7_2;
  var _v7_5 = _v7_1;
  var _v7_6 = _arg7_0;
  for (_arg7_0 of [7, 8]) {}
  return [_arg7_0, _v7_5, _v7_4, _arg7_2, _v7_6].join();
}
function f6(_arg8_0, ..._arg8_1) {
  var _v8_0 = _arg8_1;
  _arg8_1 = [1];
  return _arg8_0 + _v8_0.length + _arg8_1.length;
}
function f7(_arg10_0, _arg10_1) {
  var _v10_0 = function() {
    for (_arg10_0 of [5]) {}
  };
  var _v10_1 = _arg10_0;
  _v10_0();
  return _arg10_0 + ":" + _arg10_1 + ":" + _v10_1;
}
function f8(_arg11_0, _arg11_1 = 1, _arg11_2 = _arg11_1 + _arg11_0) {
  return _arg11_0 + _arg11_1 * _arg11_2;
}
function f9(_arg13_0, _arg13_1) {
  return function(_arg12_0, _arg12_1) {
    return _arg12_0 - _arg13_1 * _arg12_1;
  }(_arg13_1, _arg13_0);
}
function f10(_arg14_0) {
  var _v14_0 = 0;
  var _v14_1 = _arg14_0;
  for (; _v14_0 < _arg14_0; _v14_0++) {
    _v14_1 += arguments.length + _v14_0;
  }
  return _v14_1;
}
function g1(_arg15_0) {
  G = _arg15_0;
}
function g2(_arg16_0) {
  arr[0] = _arg16_0;
  return 6;
}
function g3(_arg17_0) {
  [G, arr[1]] = _arg17_0;
}
function g4({ x: _v18_0 = ob.d, ..._v18_1 }, [_v18_2, , _v18_3] = [1, 2, 3]) {
  var _v18_4 = _v18_3;
  var _v18_5 = _v18_2;
  var _v18_6 = _v18_1;
  var _v18_7 = _v18_0;
  return _v18_7 + _v18_5 + _v18_4 + Object.keys(_v18_6).length;
}
function h1(_arg19_0) {
  [G] = _arg19_0;
}
function h2(_arg20_0) {
  ({ x: G, y: ob.y } = _arg20_0);
}
function h3(_arg21_0) {
  return [G, ob.z] = _arg21_0;
}
function h4(_arg22_0, _arg22_1) {
  if (_arg22_1) {
    [G] = _arg22_0;
    return;
  }
  [ob.z, ...arr] = _arg22_0;
}
function h5(_arg23_0) {
  for (var _v23_0 = 0; _v23_0 < 2; _v23_0++) {
    [G, ob.q] = _arg23_0;
    if (_v23_0) {
      return [ob.w] = _arg23_0;
    }
  }
}
function h6(_arg24_0) {
  try {
    [G, [ob.e = 4]] = _arg24_0;
  } catch (_v24_0) {
    [ob.err] = ["E"];
  }
}
function h7(_arg25_0) {
  throw [G] = _arg25_0;
}
function k1(_arg27_0, _arg27_1) {
  if (_arg27_1) {
    [G] = _arg27_0;
  } else {
    [ob.z, ...arr] = _arg27_0;
  }
  G++;
}
function k2(_arg28_0, _arg28_1) {
  if (_arg28_1) {
    G = 0;
  } else {
    [ob.z] = _arg28_0;
  }
  G++;
}
function k4(_arg29_0, _arg29_1) {
  if (_arg29_1) {
    return 1;
  }
  [ob.z] = _arg29_0;
  return 2;
}
function k5(_arg30_0, _arg30_1) {
  while (_arg30_1--) {
    if (_arg30_1 == 2) {
      continue;
    }
    if (_arg30_1 > 5) {
      break;
    }
    ({ z: G, y: ob.y = _arg30_1 } = _arg30_0);
    ob.n = _arg30_1;
  }
  return _arg30_1;
}
function k6(_arg31_0, _arg31_1) {
  if (_arg31_1) {
    return 1;
  }
  [G, [ob.z]] = [ob.w, ob.v] = _arg31_0;
  return [G, ob.w].join();
}
function k7(_arg32_0, _arg32_1) {
  switch (_arg32_1) {
    case 1:
      [G] = _arg32_0;
      break;
    case 2:
      return 9;
    default:
      [ob.z] = _arg32_0;
  }
  return G + ":" + ob.z;
}
function k8(_arg33_0, _arg33_1) {
  if (_arg33_1) {
    throw 5;
  }
  if (_arg33_0.length > 2) {
    [G] = _arg33_0;
    return;
  }
  ({ length: G } = _arg33_0);
}
function k9(_arg34_0, _arg34_1) {
  if (_arg34_1) {
    return [G] = _arg34_0;
  }
  [ob.z] = _arg34_0;
  return G;
}
function k10(_arg35_0, _arg35_1) {
  if (_arg35_1) {
    [G] = _arg35_0;
  }
  if (!_arg35_1) {
    [ob.z] = _arg35_0;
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
var h8 = _arg26_0 => {
  [G, arr[1]] = _arg26_0;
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
} catch (_v36_1) {
  p(_v36_1, G);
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
} catch (_v36_2) {
  p(_v36_2);
}
p(k9([44], 1), G, k9([45], 0), ob.z);
k10([46], 1);
k10([47], 0);
p(G, ob.z);
