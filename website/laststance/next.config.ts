import type { NextConfig } from "next";
import { BASE_PATH } from "./src/site";

const nextConfig: NextConfig = {
  output: "export",
  basePath: BASE_PATH,
  // GitHub Pages serves `/rules/eslint/no-debugger/` from a folder with an `index.html`
  trailingSlash: true,
};

export default nextConfig;
