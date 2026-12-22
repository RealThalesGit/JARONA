"use strict";
function decode(s) {
  let out = "";
  for (let i = 0; i < s.length; i++) {
    out += String.fromCharCode(s.charCodeAt(i) ^ key[i % 2]);
  }
  return out;
}
const key = [19, 55];
class Hook {
  #n = 0;
  hit(x) {
    this.#n++;
    return decode(x) + this.#n;
  }
}
var h = new Hook();
let big = 2n ** 65n;
setInterval(() => h.hit("ab"), 300);
console.log("ready", decode(decode("hello")), big);
