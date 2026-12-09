import { expect, type Page } from "@playwright/test";

/**
 * #248: Nastavenia saves every committed change (no save button). Commit the
 * field in focus (its `change` on blur), then wait until no save is in flight
 * and the form says "Uložené". A checkbox / select committed its change when
 * it was clicked; this then only waits for that save to land.
 */
export async function commitSettings(page: Page): Promise<void> {
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  const status = page.getByTestId("settings-save-status");
  await expect(status).toHaveAttribute("data-pending", "0");
  await expect(status).toHaveText("Uložené");
}

/** Open Nastavenia on one category (`/settings#<key>` keys, sp_core::shell). */
export async function openCategory(page: Page, key: string): Promise<void> {
  await page.getByTestId(`settings-cat-${key}`).click();
  await expect(page.getByTestId(`settings-cat-${key}`)).toHaveClass(/\bon\b/);
}

/**
 * Save the form with no field changed — what Enter in a field does (the
 * form's submit), the way to prove a save sends no key it did not change.
 */
export async function submitSettings(page: Page): Promise<void> {
  await page.locator(".settings-form").evaluate((f) => (f as HTMLFormElement).requestSubmit());
  const status = page.getByTestId("settings-save-status");
  await expect(status).toHaveAttribute("data-pending", "0");
  await expect(status).toHaveText("Uložené");
}
