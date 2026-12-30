import type { Metadata } from "next";
import { SiteHeader } from "@/features/site-shell/site-header";
import { BASE_PATH } from "@/site";

export const metadata: Metadata = { title: "No such page" };

/** GitHub Pages serves this for every unknown address, for example a rule that got a new name. */
export default function NotFound() {
  return (
    <>
      <SiteHeader />
      <main id="main" className="mx-auto w-full max-w-6xl px-4 py-16 sm:px-6">
        <h1 className="text-3xl font-bold tracking-tight">No such page</h1>
        <p className="mt-3 text-lg text-muted-foreground">
          The rule may have another name.{" "}
          <a href={`${BASE_PATH}/`} className="text-primary underline underline-offset-4">
            Search all rules
          </a>
        </p>
      </main>
    </>
  );
}
