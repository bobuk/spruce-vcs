import { a } from "./a";
import { b } from "./b";
import { c } from "./c";

export function one() {
  return 11;
}

export function two() {
  return 22;
}

export function three() {
  return b(3);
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

  inc() {
    this.v += 1;
  }

  dec() {
    this.v -= 1;
  }
}

export default Box;
