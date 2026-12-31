/**
 * Groups that `@rtsao/scc` finds in a graph, in the words of `port_cases/import_groups.rs`.
 *
 * `import/no-cycle` asks it which files import each other. `library-ports.mjs` calls this.
 */
import { createRequire } from "node:module";
import { join } from "node:path";

const findGroups = createRequire(join(import.meta.dirname, "../node_modules/eslint-plugin-import/package.json"))("@rtsao/scc");

/** `targets` has one list per file, with the places of the files that it imports. */
export function want({ targets }) {
  const groups = [];
  findGroups(new Map(targets.map((own, file) => [file, own]))).forEach((files, group) => files.forEach((file) => (groups[file] = group)));
  return `${groups.join(" ")}\n`;
}

export const seeds = () => [[], [[]], [[0]], [[1], [0]], [[1], []], [[], [0]], [[1], [2], [0], [1, 4], []], [[1, 2], [], [0]], [[1], [2, 3], [1], [0]]].map((targets) => ({ targets }));

export function generate({ some, pick }) {
  const files = some(8, () => 0, 1).map((_, file) => file);
  return { targets: files.map(() => some(3, () => pick(files))) };
}
