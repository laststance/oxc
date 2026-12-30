/**
 * Serves `out/` below `/oxc/`, the way GitHub Pages does.
 *
 * `pnpm preview` and the browser tests use it. `next start` does not work with a static export.
 *
 * @example
 * node scripts/preview.mjs 4170
 */
import { createReadStream, existsSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { extname, join, normalize } from "node:path";
import { createGzip } from "node:zlib";

const ROOT = join(import.meta.dirname, "../out");
const BASE = "/oxc";
const port = Number(process.argv[2] ?? 4170);
const TYPES = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript",
  ".css": "text/css",
  ".txt": "text/plain; charset=utf-8",
  ".xml": "application/xml",
  ".woff2": "font/woff2",
  ".json": "application/json",
  ".svg": "image/svg+xml",
  ".ico": "image/x-icon",
};

createServer((request, response) => {
  const { pathname } = new URL(request.url, "http://localhost");
  // `normalize` removes `..`, so a request cannot leave the folder
  const path = join(ROOT, normalize(decodeURIComponent(pathname)).slice(BASE.length));
  const isFolder =
    pathname.startsWith(`${BASE}/`) && existsSync(path) && statSync(path).isDirectory();
  if (pathname === BASE || (isFolder && !pathname.endsWith("/"))) {
    response.writeHead(301, { location: `${pathname}/` }).end();
    return;
  }
  const file = isFolder ? join(path, "index.html") : path;
  const found = pathname.startsWith(`${BASE}/`) && existsSync(file) && statSync(file).isFile();
  const served = found ? file : join(ROOT, "404.html");
  // GitHub Pages compresses text too, so sizes in the browser match
  const isText = !served.endsWith(".woff2") && request.headers["accept-encoding"]?.includes("gzip");
  response.writeHead(found ? 200 : 404, {
    "content-type": TYPES[extname(served)] ?? "application/octet-stream",
    ...(isText && { "content-encoding": "gzip" }),
  });
  const stream = createReadStream(served);
  if (isText) stream.pipe(createGzip()).pipe(response);
  else stream.pipe(response);
}).listen(port, () => console.log(`http://localhost:${port}${BASE}/`));
