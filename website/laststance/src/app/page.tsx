import type { Metadata } from "next";
import Link from "next/link";
import { RuleSearch } from "@/features/rule-search/rule-search";
import { toRuleRow } from "@/features/rule-search/rule-row";
import { oxlintVersion, pluginSlug, rules } from "@/features/rules/rule-data";
import { SiteHeader } from "@/features/site-shell/site-header";
import { BASE_PATH } from "@/site";

const count = rules.length.toLocaleString("en");
const equalCount = rules.filter((rule) => rule.parity === "equal").length.toLocaleString("en");

export const metadata: Metadata = {
  title: "Rules",
  description: `Search all ${count} lint rules of @laststance/oxlint by name, plugin, fix and ESLint parity.`,
  alternates: { canonical: `${BASE_PATH}/` },
};

/** Hides the list of a filtered link until React has read the filters. */
const RESTORING_SCRIPT = `if(location.search)document.documentElement.dataset.restoring=""`;

export default function RulesPage() {
  const plugins = [...new Set(rules.map((rule) => rule.plugin))].map((plugin) => ({
    value: pluginSlug(plugin),
    label: plugin,
  }));
  return (
    <>
      <SiteHeader current="rules" hasSearch={false} />
      <main id="main">
        <script dangerouslySetInnerHTML={{ __html: RESTORING_SCRIPT }} />
        <div className="mx-auto max-w-[100rem] px-4 pt-6 sm:px-6 lg:pt-8">
          <h1 className="text-2xl font-bold tracking-tight text-balance">{count} lint rules</h1>
          <p className="mt-1 max-w-5xl text-muted-foreground text-pretty">
            This is Oxlint {oxlintVersion} plus rules that report exactly what their ESLint
            originals report. So far {equalCount} rules are equal.{" "}
            <Link
              href="/install/"
              prefetch={false}
              className="text-primary underline underline-offset-4"
            >
              Install it in place of oxlint
            </Link>
          </p>
        </div>
        <RuleSearch rows={rules.map(toRuleRow)} plugins={plugins} />
      </main>
    </>
  );
}
