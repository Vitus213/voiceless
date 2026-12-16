import { expect, test } from './console';

for (const [colorScheme, base, accent] of [
  ['dark', 'rgb(19, 19, 32)', 'rgb(196, 181, 253)'],
  ['light', 'rgb(244, 243, 251)', 'rgb(99, 70, 180)'],
] as const) {
  test.describe(`Noctalia ${colorScheme}`, () => {
    test.use({ colorScheme, viewport: { width: 1440, height: 960 } });

    test('console cards, navigation and search dialog', async ({ page, consoleUrl }) => {
      await page.goto(`${consoleUrl}#overview`);
      const card = page.locator('.overview-card').first();
      await expect(card).toBeVisible();
      if (process.env.GLASS_SCREENSHOTS) await page.screenshot({ path: `${process.env.GLASS_SCREENSHOTS}/overview-${colorScheme}.png` });
      await expect(page.locator('body')).toHaveCSS('background-color', base);
      await expect(card).toHaveCSS('border-radius', '20px');
      await expect(card).toHaveCSS('box-shadow', /inset/);
      for (const link of await page.locator('#nav a').all()) {
        await link.click();
        await expect(link).toHaveAttribute('aria-current', 'page');
        await expect(link).toHaveCSS('color', accent);
        await expect(page.locator('#deck')).toHaveCSS('backdrop-filter', /blur/);
        await expect(page.locator('#page h1')).toBeVisible();
      }
      await page.keyboard.press('Control+k');
      const dialog = page.getByRole('dialog');
      await expect(dialog).toHaveCSS('backdrop-filter', /blur/);
      await expect(dialog).toHaveCSS('box-shadow', /inset/);
      await expect(dialog.locator('input[type=search]')).toBeFocused();
      if (process.env.GLASS_SCREENSHOTS) await page.screenshot({ path: `${process.env.GLASS_SCREENSHOTS}/menu-${colorScheme}.png` });
    });

    test('desktop connection and error panel', async ({ page }) => {
      await page.goto(new URL('../../desktop/ui/index.html', import.meta.url).href);
      if (process.env.GLASS_SCREENSHOTS) await page.screenshot({ path: `${process.env.GLASS_SCREENSHOTS}/desktop-${colorScheme}.png` });
      await expect(page.locator('body')).toHaveCSS('background-color', base);
      await expect(page.locator('h1')).toHaveCSS('color', accent);
      await expect(page.locator('main')).toHaveCSS('border-radius', '20px');
      await expect(page.locator('main')).toHaveCSS('box-shadow', /inset/);
      await page.evaluate(() => (window as any).showMessage('服务不可用'));
      await expect(page.locator('#message')).toHaveText('服务不可用');
    });
  });
}
