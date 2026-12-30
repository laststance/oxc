import type { Code, Nodes, Root } from "mdast";
import { isValidElement, type ReactNode } from "react";
import Markdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { CodeBlock, type Verdict } from "./code-block";

const textOf = (node: Nodes): string =>
  "value" in node ? node.value : "children" in node ? node.children.map(textOf).join("") : "";

/**
 * Marks every code sample as incorrect or correct from the sentence above it.
 *
 * The Rust docs say "Examples of **incorrect** code for this rule:" before the samples. A sentence
 * that says neither, or both, ends the marking, so a config sample stays plain.
 */
function remarkVerdicts() {
  return (tree: Root) => {
    let verdict: Verdict | undefined;
    // The label of each sample says the same as this sentence
    const isPlainSentence = (node: Nodes) =>
      node.type === "paragraph"
      && /^examples? of (in)?correct code( for this rule)?:$/i.test(textOf(node).trim());
    for (const node of tree.children) {
      if (node.type === "code") {
        const { lang } = node as Code;
        if (verdict && !/^jsonc?$/.test(lang ?? "")) {
          node.data = { hProperties: { "data-verdict": verdict } } as Code["data"];
        }
      } else if (node.type === "heading" || node.type === "paragraph") {
        const text = textOf(node).toLowerCase().trim();
        // Other sentences can say "valid" without meaning the next sample
        if (node.type === "paragraph" && !text.endsWith(":") && !/^examples? of/.test(text)) {
          continue;
        }
        const isIncorrect = /\b(incorrect|invalid)\b/.test(text);
        const isCorrect = /\b(correct|valid)\b/.test(text);
        verdict = isIncorrect === isCorrect ? undefined : isIncorrect ? "incorrect" : "correct";
      }
    }
    tree.children = tree.children.filter((node, index) => {
      const next = tree.children[index + 1];
      return !(isPlainSentence(node) && next?.type === "code" && next.data);
    });
  };
}

/** Turns the VitePress boxes in the Rust docs into quotes, which Markdown knows. */
function replaceBoxes(markdown: string) {
  return markdown.replaceAll(
    /^::: ?(\w+) ?(.*)\n([^]*?)^:::$/gm,
    (_, kind: string, title: string, body: string) => {
      const heading = title || kind.charAt(0).toUpperCase() + kind.slice(1);
      return [`**${heading}**`, "", ...body.trim().split("\n")]
        .map((line) => `> ${line}`)
        .join("\n");
    },
  );
}

interface CodeProps {
  className?: string;
  children?: ReactNode;
  "data-verdict"?: Verdict;
}

const components: Components = {
  pre: ({ children }) => {
    if (!isValidElement<CodeProps>(children)) return <pre>{children}</pre>;
    const { className, children: code, "data-verdict": verdict } = children.props;
    return (
      <CodeBlock
        code={String(code)}
        language={className?.replace("language-", "") ?? "text"}
        verdict={verdict}
      />
    );
  },
};

/**
 * Renders the Markdown of a rule.
 *
 * Rule pages call it for the docs and for the options.
 *
 * @param headingShift - How many levels to push headings down, so they fit below the headings of the page.
 */
export function RuleMarkdown({
  children,
  headingShift = 0,
}: {
  children: string;
  headingShift?: number;
}) {
  const remarkShiftHeadings = () => (tree: Root) => {
    for (const node of tree.children) {
      if (node.type !== "heading") continue;
      node.depth = Math.max(2, Math.min(6, node.depth + headingShift)) as typeof node.depth;
    }
  };
  return (
    <Markdown
      remarkPlugins={[remarkGfm, remarkVerdicts, remarkShiftHeadings]}
      components={components}
      skipHtml
    >
      {replaceBoxes(children)}
    </Markdown>
  );
}
