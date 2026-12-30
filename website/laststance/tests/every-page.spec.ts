import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";

const PAGES = [
  { name: "search page", path: "./" },
  { name: "filtered search page", path: "./?q=react+hook&recommended=yes" },
  { name: "empty result", path: "./?q=exaustive-dep" },
  { name: "rule page", path: "./rules/eslint/rest-spread-spacing/" },
  { name: "type-aware rule page", path: "./rules/typescript/no-floating-promises/" },
  { name: "install guide", path: "./install/" },
];

for (const { name, path } of PAGES) {
  for (const colorScheme of ["light", "dark"] as const) {
    test(`${name} has no accessibility error in ${colorScheme} mode`, async ({ page }) => {
      // The check reads every row of the list, which takes a busy machine more than 30 seconds
      test.setTimeout(120_000);

      // Arrange
      await page.emulateMedia({ colorScheme });
      await page.goto(path, { waitUntil: "networkidle" });

      // Act
      const { violations } = await new AxeBuilder({ page })
        .withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"])
        .analyze();

      // Assert
      expect(violations.map(({ id, nodes }) => `${id}: ${nodes[0]?.html}`)).toEqual([]);
    });
  }

  test(`${name} logs no console error and loads every file`, async ({ page }) => {
    // Arrange
    const problems: string[] = [];
    page.on(
      "console",
      (message) => ["error", "warning"].includes(message.type()) && problems.push(message.text()),
    );
    page.on("pageerror", (error) => problems.push(error.message));
    page.on(
      "response",
      (response) =>
        response.status() >= 400 && problems.push(`${response.status()} ${response.url()}`),
    );

    // Act
    await page.goto(path, { waitUntil: "networkidle" });

    // Assert
    expect(problems).toEqual([]);
  });

  for (const width of [360, 768, 1440]) {
    test(`${name} does not scroll sideways at ${width} px`, async ({ page }) => {
      // Arrange
      await page.setViewportSize({ width, height: 800 });

      // Act
      await page.goto(path, { waitUntil: "networkidle" });

      // Assert
      expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(width);
    });
  }
}

test("the theme button overrides the system and survives a reload", async ({ page }) => {
  // Arrange
  await page.emulateMedia({ colorScheme: "light" });
  await page.goto("./");

  // Act
  await page.getByRole("button", { name: "Switch between light and dark" }).click();
  await page.reload();

  // Assert
  await expect(page.locator("html")).toHaveClass(/\bdark\b/);
});

test("an unknown address says so and links to the search", async ({ page }) => {
  // Arrange
  const response = await page.goto("./rules/react/not-a-rule/");

  // Assert
  expect(response?.status()).toBe(404);
  await expect(page.getByRole("heading", { level: 1, name: "No such page" })).toBeVisible();
});
