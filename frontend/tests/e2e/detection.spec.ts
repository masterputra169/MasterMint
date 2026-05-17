import { expect, test } from "@playwright/test";

test("operator can analyze an OpenSea collection URL", async ({ page }) => {
  const apiResponse = page.waitForResponse(
    (response) =>
      response.url().includes("/api/v1/detection/analyze") && response.request().method() === "POST",
  );

  await page.goto("/");
  await expect(page.getByText("Backend offline")).toHaveCount(0);
  await expect(page.getByRole("heading", { name: "Mint report preview" })).toBeVisible();

  await page.getByPlaceholder("https://opensea.io/collection/example-drop").fill(
    "https://opensea.io/collection/example-drop",
  );
  await page.getByRole("button", { name: "Analyze URL" }).click();

  const response = await apiResponse;
  expect(response.ok()).toBe(true);

  await expect(page.getByText("High")).toBeVisible();
  await expect(page.getByText("OpenSeaCollection")).toBeVisible();
  await expect(page.getByText("0x0000000000000000000000000000000000000000")).toBeVisible();
  await expect(page.getByText("0x1249c58b")).toBeVisible();
});
