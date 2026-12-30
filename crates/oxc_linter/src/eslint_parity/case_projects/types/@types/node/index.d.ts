// The part of `@types/node` that recorded cases use, so that `cargo test` needs no npm packages.
// Taken from DefinitelyTyped, see ../../LICENSE. If a case needs more, copy more from there.

interface Console {
  assert(condition?: unknown, ...data: any[]): void;
  debug(...data: any[]): void;
  error(...data: any[]): void;
  info(...data: any[]): void;
  log(...data: any[]): void;
  warn(...data: any[]): void;
}
declare var console: Console;

interface RequestInit {}
interface Response {
  readonly ok: boolean;
  json(): Promise<any>;
  text(): Promise<string>;
}
declare function fetch(input: string | URL, init?: RequestInit): Promise<Response>;

interface URL {
  href: string;
  toString(): string;
}
declare var URL: {
  prototype: URL;
  new (url: string | URL, base?: string | URL): URL;
};

declare module 'assert' {
  function assert(value: unknown, message?: string | Error): asserts value;
  namespace assert {
    function fail(message?: string | Error): never;
    /** @deprecated since v10.0.0 - use fail([message]) or other assert functions instead. */
    function fail(
      actual: unknown,
      expected: unknown,
      message?: string | Error,
      operator?: string,
      stackStartFn?: Function,
    ): never;
  }
  export = assert;
}
declare module 'node:assert' {
  import assert = require('assert');
  export = assert;
}

declare module 'fs' {
  export function access(path: string | URL, callback: (error: Error | null) => void): void;
  export function stat(path: string | URL, callback: (error: Error | null) => void): void;
  /**
   * @deprecated Since v1.0.0 - Use {@link stat} or {@link access} instead.
   */
  export function exists(path: string | URL, callback: (exists: boolean) => void): void;
}
declare module 'node:fs' {
  export * from 'fs';
}

declare module 'module' {
  class Module {}
  namespace Module {
    const builtinModules: readonly string[];
  }
  export = Module;
}
