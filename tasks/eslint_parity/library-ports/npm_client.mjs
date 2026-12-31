/**
 * The command that `eslint-plugin-import-x` tells the user to run, in the words of
 * `port_cases/npm_client.rs`.
 *
 * `library-ports.mjs` calls it. The original reads the package manager once, so each one gets a copy
 * of the module.
 */
import { join } from "node:path";

const AGENTS = ["", "npm/10.0.0 node/v24.0.0", "yarn/1.22.0", "pnpm/9.0.0 npm/?", "bun/1.1.0", "deno/2.0.0", "deno", "pnpm", "cnpm/9", "Yarn/1", "/yarn"];
const FILE = join(import.meta.dirname, "../node_modules/eslint-plugin-import-x/lib/utils/npm-client.js");
const commands = new Map();
for (const agent of AGENTS) {
  process.env.npm_config_user_agent = agent;
  const { getNpmInstallCommand } = await import(`${FILE}?agent=${encodeURIComponent(agent)}`);
  getNpmInstallCommand("a");
  commands.set(agent, getNpmInstallCommand);
}

export const want = ({ agent, name }) => `${commands.get(agent)(name)}\n`;

export const seeds = () => AGENTS.map((agent) => ({ agent, name: "a" }));

export const generate = ({ pick }) => ({ agent: pick(AGENTS), name: pick(["a", "@b/c", "d.e"]) });
