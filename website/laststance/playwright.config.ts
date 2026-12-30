import { defineConfig, devices } from "@playwright/test";

const PORT = 4171;

/** Tests run against the static export, because that is what GitHub Pages serves. Build first. */
export default defineConfig({
  testDir: "tests",
  fullyParallel: true,
  forbidOnly: Boolean(process.env.CI),
  reporter: process.env.CI ? "github" : "list",
  use: { baseURL: `http://localhost:${PORT}/oxc/`, trace: "retain-on-failure" },
  projects: [
    {
      name: "chromium",
      use: { ...devices["Desktop Chrome"], viewport: { width: 1440, height: 900 } },
    },
  ],
  webServer: {
    command: `node scripts/preview.mjs ${PORT}`,
    url: `http://localhost:${PORT}/oxc/`,
    reuseExistingServer: !process.env.CI,
  },
});
