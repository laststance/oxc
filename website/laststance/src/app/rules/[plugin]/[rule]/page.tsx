import type { Metadata } from "next";
import Link from "next/link";
import { notFound } from "next/navigation";
import type { ReactNode } from "react";
import { CodeBlock } from "@/features/docs/code-block";
import { RuleMarkdown } from "@/features/docs/markdown";
import { configExample } from "@/features/rule-page/config-example";
import { InlineCode } from "@/features/rule-page/inline-code";
import { ParitySection } from "@/features/rule-page/parity-section";
import { fixText } from "@/features/rules/fix";
import { configName, pluginSlug, rulePath, rules } from "@/features/rules/rule-data";
import { SiteHeader } from "@/features/site-shell/site-header";
import { BASE_PATH, PACKAGE_NAME, SOURCE_URL } from "@/site";

interface Params {
  params: Promise<{ plugin: string; rule: string }>;
}

export const dynamicParams = false;

export function generateStaticParams() {
  return rules.map((rule) => ({ plugin: pluginSlug(rule.plugin), rule: rule.name }));
}

const oneLine = (text: string) => text.replaceAll(/\s+/g, " ");

const findRule = async ({ params }: Params) => {
  const { plugin, rule: name } = await params;
  return (
    rules.find((rule) => pluginSlug(rule.plugin) === plugin && rule.name === name) ?? notFound()
  );
};

export async function generateMetadata(props: Params): Promise<Metadata> {
  const rule = await findRule(props);
  return {
    title: configName(rule),
    description: rule.description.replaceAll("`", ""),
    alternates: { canonical: `${BASE_PATH}${rulePath(rule)}` },
  };
}

export default async function RulePage(props: Params) {
  const rule = await findRule(props);
  const fix = fixText(rule.fix);
  const facts: [string, ReactNode][] = [
    [
      "ESLint parity",
      <a key="parity" href="#eslint">
        {rule.parity.charAt(0).toUpperCase() + rule.parity.slice(1)}
      </a>,
    ],
    [
      "Category",
      <Link key="category" href="/install/#categories" prefetch={false}>
        {rule.category}
      </Link>,
    ],
    [
      "Fixable",
      fix.flags.length > 0 ? (
        <>
          {fix.flags.map((flag) => (
            <code key={flag} className="mr-2">
              {flag}
            </code>
          ))}
          {fix.note}
        </>
      ) : (
        fix.note
      ),
    ],
    [
      "Type-aware",
      rule.typeAware ? (
        <Link key="types" href="/install/#type-aware" prefetch={false}>
          {rule.source.eslintParity ? "Yes, with typeAware" : "Yes, needs a second package"}
        </Link>
      ) : (
        "No"
      ),
    ],
    ["Recommended", rule.recommended ? "Yes" : "No"],
    rule.source.upstream
      ? ["In Oxlint since", rule.version]
      : ["In Oxlint", `No, only in ${PACKAGE_NAME}`],
  ];
  if (rule.original) {
    facts.push([
      "Original",
      `${rule.original.package} ${rule.original.version}, ${rule.original.license} license`,
    ]);
  }

  return (
    <>
      <SiteHeader />
      <main id="main" className="mx-auto w-full max-w-6xl px-4 pt-6 pb-20 sm:px-6 lg:pt-10">
        <nav
          aria-label="Breadcrumb"
          className="text-[0.9375rem] text-muted-foreground [&_a]:underline-offset-4 [&_a]:hover:underline"
        >
          <a href={`${BASE_PATH}/`}>Rules</a> /{" "}
          <a href={`${BASE_PATH}/?plugin=${pluginSlug(rule.plugin)}`}>{rule.plugin}</a>
        </nav>
        <h1 className="mt-2 font-mono text-[1.75rem] leading-tight font-bold wrap-anywhere sm:text-4xl">
          {configName(rule)}
        </h1>
        {/* Many docs open with the same sentence, and reading it twice helps nobody */}
        {!oneLine(rule.docs).includes(oneLine(rule.description)) && (
          <p className="mt-3 max-w-3xl text-lg text-pretty text-muted-foreground">
            <InlineCode text={rule.description} />
          </p>
        )}
        {rule.deprecated && (
          <p className="mt-5 max-w-3xl rounded-lg border bg-band px-4 py-3">
            <strong>Deprecated by its original.</strong> {rule.deprecated.message}
            {rule.deprecated.replacedBy.length > 0 && (
              <>
                {" "}
                Use{" "}
                {rule.deprecated.replacedBy.map(({ name, url }, index) => (
                  <span key={name}>
                    {index > 0 && " or "}
                    {url ? (
                      <a href={url} className="text-primary underline underline-offset-4">
                        <code>{name}</code>
                      </a>
                    ) : (
                      <code>{name}</code>
                    )}
                  </span>
                ))}{" "}
                instead.
              </>
            )}
          </p>
        )}

        <div className="mt-8 grid gap-x-14 gap-y-10 lg:grid-cols-[minmax(0,1fr)_18rem]">
          <aside
            aria-label="Facts"
            className="code-chip self-start lg:sticky lg:top-8 lg:order-last"
          >
            <dl className="border-t text-[0.9375rem]">
              {facts.map(([label, value]) => (
                <div
                  key={label}
                  className="flex gap-x-4 border-b py-2 lg:block [&_a]:text-primary [&_a]:underline [&_a]:underline-offset-4"
                >
                  <dt className="w-40 shrink-0 text-muted-foreground lg:text-sm">{label}</dt>
                  <dd className="min-w-0 wrap-anywhere">{value}</dd>
                </div>
              ))}
            </dl>
            <ul className="mt-4 space-y-2 text-[0.9375rem] [&_a]:text-primary [&_a]:underline [&_a]:underline-offset-4">
              <li>
                <a href="#turn-it-on">Turn it on</a>
              </li>
              {rule.docsUrl && (
                <li>
                  <a href={rule.docsUrl}>Docs of the original</a>
                </li>
              )}
              {rule.source.eslintParity && (
                <li>
                  <a href={`${SOURCE_URL}/${rule.source.eslintParity}`}>
                    Rust source{rule.source.upstream ? ", equal to ESLint" : ""}
                  </a>
                </li>
              )}
              {rule.source.upstream && (
                <li>
                  <a href={`${SOURCE_URL}/${rule.source.upstream}`}>
                    Rust source{rule.source.eslintParity ? ", upstream version" : ""}
                  </a>
                </li>
              )}
            </ul>
          </aside>

          <article className="prose-docs min-w-0">
            <RuleMarkdown headingShift={-1}>{rule.docs}</RuleMarkdown>
            {rule.optionsDocs?.trim() && (
              <>
                <h2 id="options">Options</h2>
                {typeof rule.options?.description === "string" && (
                  <RuleMarkdown>{rule.options.description}</RuleMarkdown>
                )}
                <div className="options-docs">
                  <RuleMarkdown>{rule.optionsDocs}</RuleMarkdown>
                </div>
              </>
            )}
            <h2 id="turn-it-on">Turn it on</h2>
            <CodeBlock code={configExample(rule)} language="json" title=".oxlintrc.json" canCopy />
            {rule.typeAware && rule.source.eslintParity && (
              <p>
                This rule reads types from your <code>tsconfig.json</code>. The type checker for it
                is inside the package.
              </p>
            )}
            {rule.typeAware && !rule.source.eslintParity && (
              <p>
                This rule needs type information, so install <code>oxlint-tsgolint</code> too. The{" "}
                <Link href="/install/#type-aware" prefetch={false}>
                  install guide
                </Link>{" "}
                shows how.
              </p>
            )}
            <ParitySection rule={rule} />
          </article>
        </div>
      </main>
    </>
  );
}
