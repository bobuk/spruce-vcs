import { a } from "./a";

export function one() {
  return 1;
}

export function two() {
  return 2;
}

class Box {
  constructor() {
    this.v = 0;
  }

  get() {
    return this.v;
  }
}

export default Box;
