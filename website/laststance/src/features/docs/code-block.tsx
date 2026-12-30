import { Check, X } from "lucide-react";
import { CopyButton } from "./copy-button";
import { highlight } from "./highlight";

export type Verdict = "incorrect" | "correct";

/**
 * A highlighted code sample.
 *
 * Rule pages and the install guide render it on the server.
 *
 * @param title - File name or purpose, shown above the code.
 * @param verdict - Marks an example that the rule reports, or one it accepts.
 * @param canCopy - Adds a copy button. Configs and commands have one, examples do not.
 */
export async function CodeBlock({
  code,
  language,
  title,
  verdict,
  canCopy = false,
}: {
  code: string;
  language: string;
  title?: string;
  verdict?: Verdict;
  canCopy?: boolean;
}) {
  const text = code.replace(/\n+$/, "");
  const html = await highlight(text, language);
  const hasHeader = title || verdict || canCopy;
  return (
    <figure className="code-block overflow-hidden rounded-lg border bg-code">
      {hasHeader && (
        <figcaption className="flex min-h-10 items-center gap-2 border-b px-4 text-sm font-semibold">
          {verdict === "incorrect" && (
            <>
              <X aria-hidden className="size-4 text-signal" strokeWidth={2.75} />
              Incorrect
            </>
          )}
          {verdict === "correct" && (
            <>
              <Check aria-hidden className="size-4 text-ok" strokeWidth={2.75} />
              Correct
            </>
          )}
          {title && <span className="font-mono text-[0.9375rem] font-medium">{title}</span>}
          {canCopy && (
            <span className="-mr-2.5 ml-auto">
              <CopyButton text={text} />
            </span>
          )}
        </figcaption>
      )}
      {/* Long lines scroll, and the keyboard needs focus to scroll them */}
      <pre
        tabIndex={0}
        aria-label={title ?? (verdict ? `${verdict} code` : "Code")}
        role="group"
        className="overflow-x-auto px-4 py-3 font-mono text-base leading-normal -outline-offset-2"
      >
        <code dangerouslySetInnerHTML={{ __html: html }} />
      </pre>
    </figure>
  );
}
