function dec(I) {
  let r;
  var J = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789+/=";
  var v = "";
  var W = "";
  var E = 0;
  var A = 0;
  while (true) {
    var D = I.charAt(A++);
    if (!D) {
      break;
    }
    D = J.indexOf(D);
    ~D && (r = E % 4 ? r * 64 + D : D, E++ % 4) ? v += String.fromCharCode(255 & r >> (-2 * E & 6)) : 0;
  }
  var s = 0;
  var O = v.length;
  for (; s < O; s++) {
    W += "%" + ("00" + v.charCodeAt(s).toString(16)).slice(-2);
  }
  return decodeURIComponent(W);
}
console.log(dec("AgvSBg8GD29YBgq"), dec("sKfst05b"));
