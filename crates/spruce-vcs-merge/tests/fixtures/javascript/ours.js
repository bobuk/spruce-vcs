import { a } from "./a";
import { b } from "./b";

export function one() {
  return 11;
}

export function two() {
  return 2;
}

export function three() {
  return b(3);
}

class Box {
  constructor() {
    this.v = 0;
  }

  get() {
    return this.v;
  }

  inc() {
    this.v += 1;
  }
}

export default Box;
