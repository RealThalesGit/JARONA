export default function greet(n) { return `hello ${n}`; }
export const PI = 3.14;
export let counter = 0;
export function bump() { counter++; return counter; }
export class Box { constructor(v) { this.v = v; } get() { return this.v; } }
const hidden = 42;
export { hidden as answer };
