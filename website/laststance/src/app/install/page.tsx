import type { Metadata } from "next";
import { CodeBlock } from "@/features/docs/code-block";
import { PackageManagerTabs } from "@/features/install-guide/package-manager-tabs";
import {
  addedPluginRows,
  beforeMove,
  exampleRule,
  pluginConfig,
} from "@/features/install-guide/plugin-example";
import { defaultPlugins, oxlintVersion, pluginSlug, rules } from "@/features/rules/rule-data";
import { SiteHeader } from "@/features/site-shell/site-header";
import { BASE_PATH, IS_ON_NPM, PACKAGE_NAME, SOURCE_URL } from "@/site";

export const metadata: Metadata = {
  title: "Install",
  description: `Replace oxlint with ${PACKAGE_NAME}, turn on more plugins, match ESLint, and move over from ESLint.`,
  alternates: { canonical: `${BASE_PATH}/install/` },
};

const COMMANDS = [
  { name: "npm", command: `npm install --save-dev oxlint@npm:${PACKAGE_NAME}@latest` },
  { name: "pnpm", command: `pnpm add -D oxlint@npm:${PACKAGE_NAME}@latest` },
  { name: "yarn", command: `yarn add -D oxlint@npm:${PACKAGE_NAME}@latest` },
  { name: "bun", command: `bun add -d oxlint@npm:${PACKAGE_NAME}@latest` },
];

const SECTIONS = [
  ["replace", "Replace oxlint"],
  ["plugins", "Turn on more plugins"],
  ["eslint-parity", "Report what ESLint reports"],
  ["categories", "Turn on a category"],
  ["type-aware", "Type-aware rules"],
  ["from-eslint", "Move from ESLint"],
  ["editor", "Editor setup"],
  ["differences", "What stays different"],
] as const;

const TITLES = Object.fromEntries(SECTIONS) as Record<(typeof SECTIONS)[number][0], string>;

function Heading({ id }: { id: keyof typeof TITLES }) {
  return <h2 id={id}>{TITLES[id]}</h2>;
}

export default function InstallPage() {
  const notSupported = rules.filter((rule) => rule.parity === "not supported").length;
  const compared = rules.filter((rule) => rule.parity === "upstream behavior only").length;
  const defaults = defaultPlugins
    .map((plugin) => <code key={plugin}>{plugin}</code>)
    .flatMap((item, index) => (index ? [", ", item] : [item]));

  return (
    <>
      <SiteHeader current="install" />
      <main id="main" className="mx-auto w-full max-w-6xl px-4 pt-6 pb-20 sm:px-6 lg:pt-10">
        <h1 className="text-3xl font-bold tracking-tight sm:text-4xl">Install</h1>
        <p className="mt-3 max-w-3xl text-lg text-pretty text-muted-foreground">
          {PACKAGE_NAME} takes the place of the <code>oxlint</code> package. Your config, CLI flags,
          output and editor setup keep working.
        </p>
        <div className="mt-8 grid gap-x-14 gap-y-10 lg:grid-cols-[minmax(0,1fr)_18rem]">
          <nav aria-label="On this page" className="self-start lg:sticky lg:top-8 lg:order-last">
            <ul className="border-t text-[0.9375rem]">
              {SECTIONS.map(([id, title]) => (
                <li key={id} className="border-b">
                  <a href={`#${id}`} className="block py-2 underline-offset-4 hover:underline">
                    {title}
                  </a>
                </li>
              ))}
            </ul>
          </nav>

          <article className="prose-docs min-w-0">
            <Heading id="replace" />
            {IS_ON_NPM ? null : (
              <p>
                <strong>{PACKAGE_NAME} is not on npm yet.</strong> The commands on this page work
                from its first release on.
              </p>
            )}
            <p>
              Install the fork under the name <code>oxlint</code>. The command is the same if the
              project has no linter yet.
            </p>
            <PackageManagerTabs
              commands={COMMANDS.map(({ name, command }) => ({
                name,
                block: <CodeBlock code={command} language="sh" title="Terminal" canCopy />,
              }))}
            />
            <p>
              Your <code>package.json</code> now points <code>oxlint</code> to {PACKAGE_NAME}.
              Scripts, editors and <code>{'import { defineConfig } from "oxlint"'}</code> still find
              it. Check it with your package manager:
            </p>
            <CodeBlock code={"npm ls oxlint\nnpx oxlint"} language="sh" title="Terminal" canCopy />
            <p>
              Without further config, it reports what Oxlint {oxlintVersion} reports. To go back,
              install <code>oxlint@latest</code>.
            </p>

            <Heading id="plugins" />
            {exampleRule ? (
              <>
                <p>Oxlint has no built-in version of these plugins. The fork has.</p>
                <table>
                  <thead>
                    <tr>
                      <th>Name in a config</th>
                      <th>Ported from</th>
                      <th>Rules</th>
                    </tr>
                  </thead>
                  <tbody>
                    {addedPluginRows.map(({ plugin, original, count }) => (
                      <tr key={plugin}>
                        <td>
                          <code>{plugin}</code>
                        </td>
                        <td>{original ? `${original.package} ${original.version}` : ""}</td>
                        <td>
                          <a href={`${BASE_PATH}/?plugin=${pluginSlug(plugin)}`}>{count}</a>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
                <p>
                  List the plugin in <code>plugins</code>, then turn on its rules by name:
                </p>
                <CodeBlock
                  code={pluginConfig(exampleRule)}
                  language="json"
                  title=".oxlintrc.json"
                  canCopy
                />
              </>
            ) : (
              <p>
                List a plugin in <code>plugins</code>, then turn on its rules by name.
              </p>
            )}
            <ul>
              <li>
                A <code>plugins</code> list replaces the default one, which is {defaults}. Repeat
                those names to keep their rules. ESLint core rules need no entry.
              </li>
              <li>
                Rules that Oxlint lacks stay off until your config names them. A category or{" "}
                <code>-D all</code> does not turn them on.
              </li>
              <li>
                Each <a href={`${BASE_PATH}/`}>rule page</a> has a config to copy.
              </li>
            </ul>

            <Heading id="eslint-parity" />
            <p>
              Oxlint words some messages and marks some code in its own way. This option uses the
              message, position and fix of the ESLint original:
            </p>
            <CodeBlock
              code={`{\n  "options": { "eslintParity": true },\n  "rules": {\n    "no-debugger": "error"\n  }\n}`}
              language="json"
              title=".oxlintrc.json"
              canCopy
            />
            <p>
              Without the option, <code>no-debugger</code> reports what Oxlint reports:
            </p>
            <CodeBlock
              code="eslint(no-debugger): `debugger` statement is not allowed"
              language="text"
              title="Default"
            />
            <p>With the option, it reports what ESLint reports:</p>
            <CodeBlock
              code="eslint(no-debugger): Unexpected 'debugger' statement."
              language="text"
              title="eslintParity"
            />
            <p>
              Put the option in the config file at the root of your project. It applies to every
              rule that has a version made to match ESLint. All other rules stay as they are.
            </p>
            <p>The option also changes two things around the rules, as in ESLint:</p>
            <ul>
              <li>
                <code>eslint-disable</code> comments hide exactly the reports that they hide in
                ESLint.
              </li>
              <li>
                Rules also run on TypeScript files with errors that only <code>tsc</code> reports,
                for example two members with one name.
              </li>
            </ul>

            <Heading id="categories" />
            <p>
              Each rule has one category. Only <code>correctness</code> is on by default. A category
              turns on the rules of the listed plugins:
            </p>
            <CodeBlock
              code={`{\n  "categories": {\n    "correctness": "error",\n    "suspicious": "warn"\n  }\n}`}
              language="json"
              title=".oxlintrc.json"
              canCopy
            />

            <Heading id="type-aware" />
            <p>
              <a href={`${BASE_PATH}/?types=yes`}>Type-aware rules</a> read the types of your
              project from its <code>tsconfig.json</code>. They only run with{" "}
              <code>typeAware</code>. Set both options to get the versions that match
              typescript-eslint:
            </p>
            <CodeBlock
              code={`{\n  "options": { "typeAware": true, "eslintParity": true },\n  "rules": {\n    "typescript/no-floating-promises": "error"\n  }\n}`}
              language="json"
              title=".oxlintrc.json"
              canCopy
            />
            <p>
              The type checker for them is inside the package, so there is nothing else to install.
              Without <code>eslintParity</code>, Oxlint runs its own versions, and those need a
              second package:
            </p>
            <CodeBlock
              code="npm install --save-dev oxlint-tsgolint"
              language="sh"
              title="Terminal"
              canCopy
            />

            <Heading id="from-eslint" />
            <ol>
              <li>
                <p>
                  Turn your flat config into an Oxlint config. The tool comes from the Oxlint
                  project.
                </p>
                <CodeBlock
                  code="npx @oxlint/migrate --details"
                  language="sh"
                  title="Terminal"
                  canCopy
                />
              </li>
              <li>
                <p>
                  Look at the rules it calls unsupported. The tool only knows the rules of Oxlint,
                  so <a href={`${BASE_PATH}/`}>search for them here</a> and add the ones you find.
                </p>
              </li>
              {exampleRule && (
                <li>
                  <p>
                    The tool keeps other plugins as JavaScript, in <code>jsPlugins</code>:
                  </p>
                  <CodeBlock
                    code={beforeMove(exampleRule)}
                    language="json"
                    title="Written by the tool"
                  />
                  <p>
                    If the <a href="#plugins">table above</a> lists the plugin, move it to{" "}
                    <code>plugins</code>. That runs the Rust version:
                  </p>
                  <CodeBlock
                    code={pluginConfig(exampleRule)}
                    language="json"
                    title="After the move"
                    canCopy
                  />
                </li>
              )}
              <li>
                <p>
                  Add <code>{'"options": { "eslintParity": true }'}</code>, so both linters word
                  their reports the same way.
                </p>
              </li>
              <li>
                <p>Run both and compare. Remove ESLint once you miss nothing.</p>
                <CodeBlock
                  code={"npx eslint .\nnpx oxlint"}
                  language="sh"
                  title="Terminal"
                  canCopy
                />
              </li>
            </ol>
            <p>
              Your <code>eslint-disable</code> comments keep working, also with names such as{" "}
              <code>@typescript-eslint/no-explicit-any</code>.
            </p>

            <Heading id="editor" />
            <p>
              The Oxc extensions run the <code>oxlint</code> of your project. That is the fork now,
              so there is nothing else to set.
            </p>
            <ul>
              <li>
                VS Code and Cursor:{" "}
                <a href="https://marketplace.visualstudio.com/items?itemName=oxc.oxc-vscode">
                  Oxc extension
                </a>
              </li>
              <li>
                WebStorm and IntelliJ IDEA:{" "}
                <a href="https://plugins.jetbrains.com/plugin/27061-oxc">Oxc plugin</a>
              </li>
              <li>
                Other editors: start <code>npx oxlint --lsp</code> as the language server. The{" "}
                <a href="https://oxc.rs/docs/guide/usage/linter/editors">Oxlint docs</a> list more
                editors.
              </li>
            </ul>
            <p>The schema gives you completion for every option in the config file:</p>
            <CodeBlock
              code={`{\n  "$schema": "./node_modules/oxlint/configuration_schema.json"\n}`}
              language="json"
              title=".oxlintrc.json"
              canCopy
            />

            <Heading id="differences" />
            <ul>
              <li>
                <a href={`${BASE_PATH}/?parity=upstream-behavior-only`}>
                  {compared.toLocaleString("en")} rules
                </a>{" "}
                have upstream behavior only. Messages, positions and some reports can differ from
                ESLint.
              </li>
              {notSupported > 0 && (
                <li>
                  <a href={`${BASE_PATH}/?parity=not-supported`}>
                    {notSupported.toLocaleString("en")} {notSupported === 1 ? "rule" : "rules"}
                  </a>{" "}
                  cannot match ESLint in every case. Each page shows the smallest program with a
                  different result.
                </li>
              )}
              <li>
                Reports name the rule in Oxlint style, for example <code>eslint(no-debugger)</code>{" "}
                and <code>typescript(no-explicit-any)</code>.
              </li>
              <li>
                <code>react</code> holds the rules of three packages: eslint-plugin-react,
                eslint-plugin-react-hooks and eslint-plugin-react-refresh.
              </li>
              <li>
                The <code>correctness</code> rules are on without any config. ESLint starts with no
                rules.
              </li>
              <li>
                The linter does not read <code>eslint.config.js</code> or ESLint parsers. It parses
                JavaScript, JSX and TypeScript itself, and it does not parse Flow.
              </li>
              <li>
                Plugins that nobody has ported yet still run through <code>jsPlugins</code>. The{" "}
                <a href={`${SOURCE_URL}/tasks/eslint_parity/ROADMAP.md`}>list of next plugins</a>{" "}
                shows what comes when.
              </li>
            </ul>
          </article>
        </div>
      </main>
    </>
  );
}
