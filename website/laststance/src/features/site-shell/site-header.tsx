import { Search } from "lucide-react";
import Link from "next/link";
import { BASE_PATH, PACKAGE_NAME, REPOSITORY_URL } from "@/site";
import { ThemeToggle } from "./theme-toggle";

const LINK =
  "rounded-sm px-2 py-2 hover:underline underline-offset-4 aria-[current=page]:font-semibold";

/**
 * Header of every page.
 *
 * @param current - Page to mark in the navigation.
 * @param hasSearch - Adds a small search box. The search page has its own large one.
 */
export function SiteHeader({
  current,
  hasSearch = true,
}: {
  current?: "rules" | "install";
  hasSearch?: boolean;
}) {
  return (
    <header className="border-b">
      <div className="mx-auto flex max-w-[100rem] flex-wrap items-center gap-x-1 gap-y-2 px-4 py-2 text-[0.9375rem] sm:gap-x-3 sm:px-6">
        <Link
          href="/"
          prefetch={false}
          className="mr-auto rounded-sm py-2 font-mono text-[1.0625rem] font-bold"
        >
          {PACKAGE_NAME}
        </Link>
        {hasSearch && (
          // A plain form works before and without JavaScript
          <form
            action={`${BASE_PATH}/`}
            role="search"
            className="relative order-last w-full md:order-none md:w-72"
          >
            <Search
              aria-hidden
              className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-muted-foreground"
            />
            <input
              data-search-input
              name="q"
              type="search"
              aria-label="Search rules"
              placeholder="Search rules"
              autoComplete="off"
              spellCheck={false}
              className="h-10 w-full rounded-lg border border-input bg-background pr-3 pl-9 text-base placeholder:text-muted-foreground"
            />
          </form>
        )}
        <nav aria-label="Main" className="flex items-center sm:gap-1">
          <Link
            href="/"
            prefetch={false}
            aria-current={current === "rules" ? "page" : undefined}
            className={LINK}
          >
            Rules
          </Link>
          <Link
            href="/install/"
            prefetch={false}
            aria-current={current === "install" ? "page" : undefined}
            className={LINK}
          >
            Install
          </Link>
          <a href={REPOSITORY_URL} className={`${LINK} max-sm:hidden`}>
            GitHub
          </a>
        </nav>
        <ThemeToggle />
      </div>
    </header>
  );
}
