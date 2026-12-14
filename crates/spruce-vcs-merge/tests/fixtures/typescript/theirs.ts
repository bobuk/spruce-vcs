import { A } from "./a";
import { C } from "./c";

export interface Shape {
  name: string;
  color: string;
}

export class Store {
  private items: string[] = [];

  add(x: string): void {
    this.items.push(x);
  }

  count(): number {
    return this.items.length;
  }
}

export function size(s: Store): number {
  return s.count();
}
