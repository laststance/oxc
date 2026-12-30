// The part of `@types/react` that recorded cases use, so that `cargo test` needs no npm packages.
// Taken from DefinitelyTyped, see ../LICENSE. If a case needs more, copy more from there.

export = React;
export as namespace React;

declare namespace React {
  type Key = string | number | bigint;

  interface Attributes {
    key?: Key | null | undefined;
  }

  namespace JSX {
    interface IntrinsicElements {
      div: Attributes;
    }
  }
}
