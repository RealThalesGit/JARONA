// The functions of a module come first, and end with a `return` of their own.
export function k() { return typeof w; }
const got = [];
{
  let s = 713205;
  while (s !== 990127) {
    switch (s) {
      case 713205: s = got.length ? 120833 : 845511; break;
      case 120833: got.push("never"); s = 713205; break;
      case 845511: try { got.push(k()); } finally { got.push("f"); } s = 990127; break;
    }
  }
}
var w = 1;
console.log(got.join());
