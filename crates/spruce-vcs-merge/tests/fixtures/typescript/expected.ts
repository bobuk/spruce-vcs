import { A } from "./a";
import { B } from "./b";
import { C } from "./c";

export interface Shape {
  name: string;
  area(): number;
  color: string;
}

export class Store {
  private items: string[] = [];

  add(x: string): void {
    this.items.push(x);
  }

  clear(): void {
    this.items = [];
  }

  count(): number {
    return this.items.length;
  }
}

export function size(s: Store): number {
  return s.count();
}
