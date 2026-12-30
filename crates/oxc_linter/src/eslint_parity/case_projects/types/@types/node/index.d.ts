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
