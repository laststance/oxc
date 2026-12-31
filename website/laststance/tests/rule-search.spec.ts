import { expect, test } from "@playwright/test";

const ROWS = "[data-rule-link]";

test.beforeEach(async ({ page }) => {
  await page.goto("./");
});

test.describe("search box", () => {
  test("a rule name puts that rule first", async ({ page }) => {
    // Arrange
    const box = page.getByRole("searchbox", { name: "Search rules" });

    // Act
    await box.fill("jsx-key");

    // Assert
    await expect(page.locator(ROWS).first()).toHaveText("react/jsx-key");
  });

  test("a name without hyphens still finds the rule", async ({ page }) => {
    // Arrange
    const box = page.getByRole("searchbox", { name: "Search rules" });

    // Act
    await box.fill("nounusedvars");

    // Assert
    await expect(page.locator(ROWS).first()).toHaveText("no-unused-vars");
  });

  test("a name pasted from an ESLint config finds the Oxlint rule", async ({ page }) => {
    // Arrange
    const box = page.getByRole("searchbox", { name: "Search rules" });

    // Act
    await box.fill("@typescript-eslint/no-explicit-any");

    // Assert
    await expect(page.locator(ROWS).first()).toHaveText("typescript/no-explicit-any");
  });

  test("words from the description find a rule whose name lacks them", async ({ page }) => {
    // Arrange
    const box = page.getByRole("searchbox", { name: "Search rules" });

    // Act
    await box.fill("promise-like");

    // Assert
    await expect(
      page.getByRole("link", { name: "typescript/no-floating-promises", exact: true }),
    ).toBeVisible();
  });

  test("the box marks the matching letters in the list", async ({ page }) => {
    // Arrange
    const box = page.getByRole("searchbox", { name: "Search rules" });

    // Act
    await box.fill("debugger");

    // Assert
    await expect(
      page.getByRole("link", { name: "no-debugger", exact: true }).locator("mark"),
    ).toHaveText("debugger");
  });
});

test.describe("filters", () => {
  const filters = [
    {
      group: "ESLint parity",
      value: "Equal",
      url: "parity=equal",
      shown: "no-debugger",
      // Oxlint invented this rule, so it can never equal an original
      hidden: "bad-comparison-sequence",
    },
    {
      group: "ESLint parity",
      value: "Upstream behavior only",
      url: "parity=upstream-behavior-only",
      shown: "bad-comparison-sequence",
      hidden: "no-debugger",
    },
    {
      group: "Fixable",
      value: "Fix",
      url: "fix=fix",
      shown: "rest-spread-spacing",
      hidden: "jsx-key",
    },
    {
      group: "Fixable",
      value: "Suggestion",
      url: "fix=suggestion",
      shown: "no-floating-promises",
      hidden: "jsx-key",
    },
    {
      group: "Fixable",
      value: "No",
      url: "fix=none",
      shown: "jsx-key",
      hidden: "rest-spread-spacing",
    },
    {
      group: "Type-aware",
      value: "Yes",
      url: "types=yes",
      shown: "no-floating-promises",
      hidden: "no-debugger",
    },
    {
      group: "Type-aware",
      value: "No",
      url: "types=no",
      shown: "no-debugger",
      hidden: "no-floating-promises",
    },
    {
      group: "Recommended",
      value: "Yes",
      url: "recommended=yes",
      shown: "no-debugger",
      hidden: "rest-spread-spacing",
    },
    {
      group: "Recommended",
      value: "No",
      url: "recommended=no",
      shown: "rest-spread-spacing",
      hidden: "no-debugger",
    },
    {
      group: "Deprecated",
      value: "Yes",
      url: "deprecated=yes",
      shown: "rest-spread-spacing",
      hidden: "no-debugger",
    },
    {
      group: "Deprecated",
      value: "No",
      url: "deprecated=no",
      shown: "no-debugger",
      hidden: "rest-spread-spacing",
    },
    {
      group: "Plugin",
      value: "react",
      url: "plugin=react",
      shown: "jsx-key",
      hidden: "no-debugger",
    },
  ];

  for (const { group, value, url, shown, hidden } of filters) {
    test(`${group}: ${value} lists only its rules, as many as its count says`, async ({ page }) => {
      // Arrange
      const option = page
        .getByRole("group", { name: group })
        .locator("label")
        .filter({ hasText: new RegExp(`^${value}[\\d,]+$`) });
      const count = (await option.innerText()).replace(value, "").trim();

      // Act
      await option.click();

      // Assert
      await expect(page.getByRole("status").first()).toHaveText(new RegExp(`^${count} rules?$`));
      await expect(page.locator(ROWS)).toHaveCount(Number(count.replace(",", "")));
      await expect(
        page
          .locator(ROWS)
          .filter({ hasText: new RegExp(`(^|/)${shown}$`) })
          .first(),
      ).toBeVisible();
      await expect(
        page.locator(ROWS).filter({ hasText: new RegExp(`(^|/)${hidden}$`) }),
      ).toHaveCount(0);
      await expect(page).toHaveURL(new RegExp(`\\?${url}$`));
    });
  }

  test("counts follow the search text", async ({ page }) => {
    // Arrange
    const react = page
      .getByRole("group", { name: "Plugin" })
      .locator("label")
      .filter({ hasText: /^react[\d,]+$/ });

    // Act
    await page.getByRole("searchbox", { name: "Search rules" }).fill("react/jsx-key");

    // Assert
    await expect(react).toHaveText("react1");
    await expect(page.getByRole("status").first()).toHaveText("1 rule");
  });
});

test.describe("keyboard", () => {
  test("slash focuses the box, arrows move through the rows, Enter opens the rule", async ({
    page,
  }) => {
    // Arrange
    const box = page.getByRole("searchbox", { name: "Search rules" });
    await page.keyboard.press("/");
    await expect(box).toBeFocused();
    await page.keyboard.type("no-unused");
    await expect(page.locator(ROWS).first()).toHaveText("no-unused-vars");

    // Act
    await page.keyboard.press("ArrowDown");
    await expect(page.locator(ROWS).first()).toBeFocused();
    await page.keyboard.press("ArrowDown");
    await expect(page.locator(ROWS).nth(1)).toBeFocused();
    await page.keyboard.press("ArrowUp");
    await page.keyboard.press("ArrowUp");
    await expect(box).toBeFocused();
    await page.keyboard.press("ArrowDown");
    await page.keyboard.press("Enter");

    // Assert
    await expect(page.getByRole("heading", { level: 1, name: "no-unused-vars" })).toBeVisible();
  });

  test("Enter right after typing opens the best match, not the row from before", async ({
    page,
  }) => {
    // Arrange
    await page.getByRole("searchbox", { name: "Search rules" }).focus();

    // Act
    await page.keyboard.type("no-debugger", { delay: 0 });
    await page.keyboard.press("Enter");

    // Assert
    await expect(page.getByRole("heading", { level: 1, name: "no-debugger" })).toBeVisible();
  });

  test("an arrow key right after typing keeps the focus in the new list", async ({ page }) => {
    // Arrange
    await page.getByRole("searchbox", { name: "Search rules" }).focus();

    // Act
    await page.keyboard.type("no-unused", { delay: 0 });
    await page.keyboard.press("ArrowDown");

    // Assert
    await expect(page.getByRole("link", { name: "no-unused-vars", exact: true })).toBeFocused();
  });

  test("a focused row stays below the search box that sticks to the top", async ({ page }) => {
    // Arrange
    await page.getByRole("searchbox", { name: "Search rules" }).focus();
    for (let step = 0; step < 40; step++) await page.keyboard.press("ArrowDown");

    // Act
    for (let step = 0; step < 20; step++) await page.keyboard.press("ArrowUp");

    // Assert
    const row = await page.locator(ROWS).nth(19).boundingBox();
    const status = await page.getByRole("status").first().boundingBox();
    expect(row!.y).toBeGreaterThan(status!.y + status!.height);
  });

  test("Escape clears the search text", async ({ page }) => {
    // Arrange
    const box = page.getByRole("searchbox", { name: "Search rules" });
    await box.fill("jsx-key");

    // Act
    await page.keyboard.press("Escape");

    // Assert
    await expect(box).toHaveValue("");
    await expect(page.getByRole("link", { name: "accessor-pairs", exact: true })).toBeVisible();
  });
});

test.describe("state in the URL", () => {
  test("a reload keeps the search text and every filter", async ({ page }) => {
    // Arrange
    await page.getByRole("searchbox", { name: "Search rules" }).fill("jsx");
    await page
      .getByRole("group", { name: "Plugin" })
      .locator("label")
      .filter({ hasText: /^react[\d,]+$/ })
      .click();
    await page
      .getByRole("group", { name: "Recommended" })
      .locator("label")
      .filter({ hasText: /^Yes/ })
      .click();
    await expect(page).toHaveURL(/\?q=jsx&recommended=yes&plugin=react$/);
    const before = await page.locator(ROWS).allInnerTexts();

    // Act
    await page.reload();

    // Assert
    await expect(page.getByRole("searchbox", { name: "Search rules" })).toHaveValue("jsx");
    await expect(page.getByRole("checkbox", { name: /^react\s?\d+/ })).toBeChecked();
    await expect(page.locator(ROWS)).toHaveText(before);
    await expect(page.locator(ROWS).first()).toBeVisible();
  });

  test("Back from a rule page returns to the same list", async ({ page }) => {
    // Arrange
    await page.getByRole("searchbox", { name: "Search rules" }).fill("jsx-key");
    await page.getByRole("link", { name: "react/jsx-key", exact: true }).click();
    await expect(page.getByRole("heading", { level: 1, name: "react/jsx-key" })).toBeVisible();

    // Act
    await page.goBack();

    // Assert
    await expect(page.getByRole("searchbox", { name: "Search rules" })).toHaveValue("jsx-key");
    await expect(page.locator(ROWS).first()).toHaveText("react/jsx-key");
  });

  test("Rules in the header resets a filtered list", async ({ page }) => {
    // Arrange
    await page.goto("./?q=jsx-key&plugin=react");
    await expect(page.locator(ROWS).first()).toHaveText("react/jsx-key");

    // Act
    await page
      .getByRole("navigation", { name: "Main" })
      .getByRole("link", { name: "Rules" })
      .click();

    // Assert
    await expect(page.getByRole("searchbox", { name: "Search rules" })).toHaveValue("");
    await expect(page.getByRole("link", { name: "accessor-pairs", exact: true })).toBeVisible();
  });
});

test.describe("empty result", () => {
  test("filters that hide every match can be cleared in place", async ({ page }) => {
    // Arrange
    await page.goto("./?q=no-debugger&plugin=react");
    await expect(page.getByText("No rule matches no-debugger with these filters")).toBeVisible();

    // Act
    await page.getByRole("button", { name: /^Clear filters and show/ }).click();

    // Assert
    await expect(page.locator(ROWS).first()).toHaveText("no-debugger");
  });

  test("a typo offers the rule that was meant", async ({ page }) => {
    // Arrange
    const box = page.getByRole("searchbox", { name: "Search rules" });

    // Act
    await box.fill("exaustive-dep");

    // Assert
    await expect(page.getByText("Rules with a similar name:")).toBeVisible();
    await expect(page.getByRole("link", { name: "react/exhaustive-deps", exact: true })).toBeVisible();
  });
});
