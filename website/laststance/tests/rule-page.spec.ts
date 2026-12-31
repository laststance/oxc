import { expect, test } from "@playwright/test";

test("a rule page shows what the rule does, both examples, options, config and links", async ({
  page,
}) => {
  // Arrange
  await page.goto("./rules/eslint/rest-spread-spacing/");

  // Assert
  await expect(page.getByRole("heading", { level: 1, name: "rest-spread-spacing" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "What it does" })).toBeVisible();
  await expect(page.getByRole("group", { name: "incorrect code" })).toContainText("fn(... args);");
  await expect(page.getByRole("group", { name: "correct code", exact: true })).toContainText(
    "fn(...args);",
  );
  await expect(page.getByRole("heading", { name: "Options" })).toBeVisible();
  await expect(page.getByRole("group", { name: ".oxlintrc.json" })).toContainText(
    '"rest-spread-spacing": "error"',
  );
  await expect(page.getByRole("link", { name: "Docs of the original" })).toHaveAttribute(
    "href",
    "https://eslint.org/docs/latest/rules/rest-spread-spacing",
  );
  await expect(page.getByRole("link", { name: "Rust source" })).toHaveAttribute(
    "href",
    "https://github.com/laststance/oxc/blob/laststance/oxlint/crates/oxc_linter/src/eslint_parity/rules/eslint/rest_spread_spacing.rs",
  );
});

test("the config of a rule with two versions asks for the one that matches ESLint", async ({
  page,
}) => {
  // Arrange
  await page.goto("./rules/eslint/no-debugger/");

  // Assert
  await expect(page.getByRole("group", { name: ".oxlintrc.json" })).toContainText(
    '"options": { "eslintParity": true }',
  );
});

test("the config of a plugin rule keeps the default plugins on", async ({ page }) => {
  // Arrange
  await page.goto("./rules/react/jsx-key/");

  // Assert
  await expect(page.getByRole("group", { name: ".oxlintrc.json" })).toContainText(
    '"plugins": ["oxc", "typescript", "unicorn", "react"]',
  );
});

test("the copy button puts a working config in the clipboard", async ({ page, context }) => {
  // Arrange
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.goto("./rules/react/jsx-key/");

  // Act
  await page.getByRole("button", { name: "Copy" }).click();

  // Assert
  await expect(page.getByRole("status").filter({ hasText: "Copied" })).toHaveText("Copied");
  const copied = await page.evaluate(() => navigator.clipboard.readText());
  expect(JSON.parse(copied).rules).toEqual({ "react/jsx-key": "error" });
});

test("slash and Enter on a rule page search from the header", async ({ page }) => {
  // Arrange
  await page.goto("./rules/react/jsx-key/");
  const search = page.locator("[data-search-input]");

  // Act
  // The page shows up before its script runs, and a key that comes earlier is lost
  await expect(async () => {
    await page.keyboard.press("/");
    await expect(search).toBeFocused({ timeout: 500 });
  }).toPass();
  await page.keyboard.type("no-debugger");
  await page.keyboard.press("Enter");

  // Assert
  await expect(page).toHaveURL(/\/oxc\/\?q=no-debugger$/);
  await expect(page.locator("[data-rule-link]").first()).toHaveText("no-debugger");
});
