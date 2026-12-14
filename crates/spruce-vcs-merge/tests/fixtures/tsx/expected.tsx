import React from "react";
import { useState } from "react";
import { clsx } from "clsx";

export function Title(props: { text: string }) {
  return <h1>{props.text}</h1>;
}

export function Counter() {
  const [n, setN] = useState(0);
  return <button onClick={() => setN(n + 1)}>{n}</button>;
}

export function Badge(props: { on: boolean }) {
  return <span className={clsx({ on: props.on })}>!</span>;
}
