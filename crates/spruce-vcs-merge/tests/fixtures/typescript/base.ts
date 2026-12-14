import { A } from "./a";

export interface Shape {
  name: string;
}

export class Store {
  private items: string[] = [];

  add(x: string): void {
    this.items.push(x);
  }
}

export function size(s: Store): number {
  return 0;
}
