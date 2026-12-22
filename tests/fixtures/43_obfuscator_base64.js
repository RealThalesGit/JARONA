// obfuscator.io string decoder: a ternary whose condition is
// `a && (x = ..., b)`, with an assignment inside the condition.
function dec(I) {
  var J = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789+/=";
  var v = "", W = "";
  for (var E = 0, r, D, A = 0; D = I.charAt(A++); ~D && (r = E % 4 ? r * 64 + D : D, E++ % 4) ? v += String.fromCharCode(255 & r >> (-2 * E & 6)) : 0) {
    D = J.indexOf(D);
  }
  for (var s = 0, O = v.length; s < O; s++) {
    W += "%" + ("00" + v.charCodeAt(s).toString(16)).slice(-2);
  }
  return decodeURIComponent(W);
}
console.log(dec("AgvSBg8GD29YBgq"), dec("sKfst05b"));
