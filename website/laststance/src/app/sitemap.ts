import type { MetadataRoute } from "next";
import { rulePath, rules } from "@/features/rules/rule-data";
import { BASE_PATH, ORIGIN } from "@/site";

export const dynamic = "force-static";

/** Lists every page for search engines, because the static search page links only the first rules. */
export default function sitemap(): MetadataRoute.Sitemap {
  return ["/", "/install/", ...rules.map(rulePath)].map((path) => ({
    url: `${ORIGIN}${BASE_PATH}${path}`,
  }));
}
