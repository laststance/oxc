import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";

test.use({ viewport: { width: 360, height: 780 }, hasTouch: true, isMobile: true });

test("the filter sheet narrows the list and says how many rules it will show", async ({ page }) => {
  // Arrange
  await page.goto("./");
  await page.getByRole("button", { name: "Filters" }).tap();
  const sheet = page.getByRole("dialog", { name: "Filters" });

  // Act
  await sheet
    .getByRole("group", { name: "Type-aware" })
    .locator("label")
    .filter({ hasText: /^Yes/ })
    .tap();
  const button = sheet.getByRole("button", { name: /^Show \d+ rules$/ });
  const count = (await button.innerText()).replace(/\D/g, "");
  await button.tap();

  // Assert
  await expect(sheet).toBeHidden();
  await expect(page.getByRole("status").first()).toHaveText(`${count} rules`);
  await expect(
    page.getByRole("link", { name: "typescript/await-thenable", exact: true }),
  ).toBeVisible();
});

test("the open filter sheet has no accessibility error", async ({ page }) => {
  // Arrange
  await page.goto("./");
  await page.getByRole("button", { name: "Filters" }).tap();
  const sheet = page.getByRole("dialog", { name: "Filters" });
  await expect(sheet).toBeVisible();
  // The sheet fades in, and half-transparent text would fail the contrast check
  await sheet.evaluate((element) =>
    Promise.all(element.getAnimations().map((animation) => animation.finished)),
  );

  // Act
  const { violations } = await new AxeBuilder({ page }).include('[role="dialog"]').analyze();

  // Assert
  expect(violations.map(({ id, nodes }) => `${id}: ${nodes[0]?.html}`)).toEqual([]);
});
