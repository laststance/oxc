/**
 * Runs every config that the site shows through the linter, so no page offers one that fails.
 *
 * Run it after `pnpm build`, whenever rules or `configExample` change. It reads the built pages,
 * which is what a reader copies.
 *
 * @example
 * // The project needs `oxlint-tsgolint` for the type-aware rules
 * node scripts/check-configs.mjs ~/some-project ../../target/debug/oxlint
 */
import { execFile } from "node:child_process";
import { globSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { join, relative, resolve } from "node:path";

const OUT = join(import.meta.dirname, "../out");
const project = resolve(process.argv[2] ?? ".");
const binary = resolve(process.argv[3] ?? join(project, "node_modules/.bin/oxlint"));

const ENTITIES = { "&quot;": '"', "&#x27;": "'", "&lt;": "<", "&gt;": ">", "&amp;": "&" };
const textOf = (html) =>
  html.replaceAll(/<[^>]+>/g, "").replaceAll(/&[^;]+;/g, (entity) => ENTITIES[entity]);

const configs = globSync(["rules/*/*/index.html", "install/index.html"], { cwd: OUT }).flatMap(
  (page) => {
    const html = readFileSync(join(OUT, page), "utf8");
    return [...html.matchAll(/aria-label="\.oxlintrc\.json"[^>]*><code>([^]*?)<\/code>/g)].map(
      ([, code]) => ({ page, config: textOf(code) }),
    );
  },
);
if (configs.length === 0) throw new Error("no config in out/, run `pnpm build` first");

// Inside the project, so the linter finds its type-aware backend and `node_modules`
const place = mkdtempSync(join(project, "check-configs-"));
writeFileSync(join(place, "empty.ts"), "export {};\n");
const failed = [];
const queue = configs.map((entry, index) => ({ ...entry, index }));
const worker = async () => {
  for (let entry = queue.pop(); entry; entry = queue.pop()) {
    const file = join(place, `${entry.index}.json`);
    writeFileSync(file, entry.config);
    const output = await new Promise((done) =>
      execFile(
        binary,
        ["-c", file, join(place, "empty.ts")],
        { cwd: project },
        (error, stdout, stderr) => done(stdout + stderr),
      ),
    );
    // A rule may report the sample file. Only a config that loads gets as far as this line.
    if (!output.includes("Finished in")) failed.push(`${entry.page}\n${output.trim()}`);
  }
};
await Promise.all(Array.from({ length: Math.ceil(availableParallelism() / 2) }, worker));
if (failed.length > 0) console.log(failed.join("\n\n"));
console.log(
  `${configs.length - failed.length} of ${configs.length} configs work, checked with ${relative(process.cwd(), binary)}`,
);
rmSync(place, { recursive: true });
process.exit(failed.length === 0 ? 0 : 1);
