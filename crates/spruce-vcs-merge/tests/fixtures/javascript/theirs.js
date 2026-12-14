import { a } from "./a";
import { c } from "./c";

export function one() {
  return 1;
}

export function two() {
  return 22;
}

export function four() {
  return c(4);
}

class Box {
  constructor() {
    this.v = 0;
  }

  get() {
    return this.v;
  }

  dec() {
    this.v -= 1;
  }
}

export default Box;
