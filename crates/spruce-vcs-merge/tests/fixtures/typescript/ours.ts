import { A } from "./a";
import { B } from "./b";

export interface Shape {
  name: string;
  area(): number;
}

export class Store {
  private items: string[] = [];

  add(x: string): void {
    this.items.push(x);
  }

  clear(): void {
    this.items = [];
  }
}

export function size(s: Store): number {
  return 0;
}
