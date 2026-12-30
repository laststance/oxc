import { oxlintVersion } from "@/features/rules/rule-data";
import { REPOSITORY_URL, SOURCE_URL } from "@/site";

/** Footer of every page. It credits the projects that the rules come from. */
export function SiteFooter() {
  return (
    <footer className="mt-auto border-t">
      <p className="mx-auto max-w-[100rem] px-4 py-6 text-sm text-muted-foreground sm:px-6 [&_a]:underline [&_a]:underline-offset-4">
        A fork of <a href="https://oxc.rs/docs/guide/usage/linter">Oxlint</a> {oxlintVersion} by
        Laststance.io, under the <a href={`${SOURCE_URL}/LICENSE`}>MIT license</a>. Each rule page
        names the original plugin and its license. <a href={REPOSITORY_URL}>Source on GitHub</a>
      </p>
    </footer>
  );
}
