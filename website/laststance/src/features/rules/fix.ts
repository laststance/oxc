export type FixGroup = "fix" | "suggestion" | "none";

/** Groups the ten Rust fix kinds by what a reader looks for: does `--fix` help, or do I pick a suggestion? */
export function fixGroup(fix: string): FixGroup {
  if (!/^(fixable|conditional)_/.test(fix)) return "none";
  // `safe_fix_or_suggestion` contains both words, and the fix is the stronger promise
  return /_fix(_|$)/.test(fix) ? "fix" : "suggestion";
}

/** Says which CLI flag applies the fix, and whether every report has one. */
export function fixText(fix: string): { flags: string[]; note: string } {
  const some = fix.startsWith("conditional_") ? "Some reports have one." : "";
  if (fix === "pending") return { flags: [], note: "None yet. Oxlint plans one." };
  if (fixGroup(fix) === "none") return { flags: [], note: "None" };
  const dangerous = fix.includes("dangerous");
  const flags: string[] = [];
  if (fixGroup(fix) === "fix") flags.push(dangerous ? "--fix-dangerously" : "--fix");
  // A dangerous suggestion still needs the dangerous flag
  if (fix.includes("suggestion")) flags.push(dangerous ? "--fix-dangerously" : "--fix-suggestions");
  return { flags: [...new Set(flags)], note: some };
}
