import { createHighlighter } from "shiki";
import { createCssVariablesTheme } from "shiki/core";

const LANGUAGES = [
  "jsx",
  "tsx",
  "typescript",
  "vue",
  "json",
  "jsonc",
  "html",
  "css",
  "shellscript",
] as const;

/** Names in the rule docs that are not a grammar of their own. JSX grammar also reads plain JavaScript. */
const ALIASES: Record<string, (typeof LANGUAGES)[number]> = {
  js: "jsx",
  javascript: "jsx",
  mjs: "jsx",
  cjs: "jsx",
  ts: "typescript",
  mts: "typescript",
  cts: "typescript",
  sh: "shellscript",
  bash: "shellscript",
};

const theme = createCssVariablesTheme({
  name: "site",
  variablePrefix: "--shiki-",
  fontStyle: false,
});
const highlighter = createHighlighter({ langs: [...LANGUAGES], themes: [theme] });

/**
 * Turns code into HTML with one class per token kind. `globals.css` colors the classes.
 *
 * `CodeBlock` calls it at build time, so the browser loads no highlighter.
 *
 * @returns The inner HTML of a `<code>` element.
 */
export async function highlight(code: string, language: string): Promise<string> {
  const name = language.toLowerCase();
  const lang = ALIASES[name] ?? LANGUAGES.find((known) => known === name) ?? "text";
  const html = (await highlighter).codeToHtml(code, { lang, theme: "site", structure: "inline" });
  return (
    html
      .replaceAll(/<span style="color:var\(--shiki-token-([\w-]+)\)">/g, '<span class="t-$1">')
      // Inside `<pre>` a real line break does the same, and copied text keeps it
      .replaceAll("<br>", "\n")
      // Text in the default color needs no element
      .replaceAll(
        /<span style="color:var\(--shiki-(?:foreground|token-p\w+)\)">([^<]*)<\/span>/g,
        "$1",
      )
  );
}
