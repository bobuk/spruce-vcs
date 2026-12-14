import React from "react";
import { clsx } from "clsx";

export function Title(props: { text: string }) {
  return <h1>{props.text}</h1>;
}

export function Badge(props: { on: boolean }) {
  return <span className={clsx({ on: props.on })}>!</span>;
}
