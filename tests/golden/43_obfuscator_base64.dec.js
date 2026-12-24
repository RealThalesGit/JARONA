function dec(I) {
  var D, r;
  var J = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789+/=";
  var v = "";
  var W = "";
  var E = 0;
  var A = 0;
  while (D = I.charAt(A++)) {
    D = J.indexOf(D);
    if (~D && (r = E % 4 ? r * 64 + D : D, E++ % 4)) {
      v += String.fromCharCode(255 & r >> (-2 * E & 6));
    }
  }
  for (var s = 0, O = v.length; s < O; s++) {
    W += "%" + ("00" + v.charCodeAt(s).toString(16)).slice(-2);
  }
  return decodeURIComponent(W);
}
console.log(dec("AgvSBg8GD29YBgq"), dec("sKfst05b"));
