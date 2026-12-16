import { readFile } from 'node:fs/promises';
import { expect, test } from './console';

test('both Tauri startup pages request the TaiL window bounds', async () => {
  const host = await readFile(new URL('../../desktop/src/main.rs', import.meta.url), 'utf8');
  expect(host.match(/\.inner_size\(1220\.0, 800\.0\)\s*\.min_inner_size\(860\.0, 560\.0\)/g)).toHaveLength(2);
});

for (const [width, height, locale] of [
  [1220, 800, 'zh-CN'], [860, 560, 'zh-CN'], [390, 844, 'zh-CN'],
  [860, 560, 'en-US'], [390, 844, 'en-US'],
] as const) {
  test.describe(`TaiL ${width} ${locale}`, () => {
    test.use({ locale, viewport: { width, height }, colorScheme: 'dark' });
    test('all console routes and anchored display menu', async ({ page, consoleUrl }) => {
      await page.goto(`${consoleUrl}#overview`);
      await expect(page.locator('.overview-card').first()).toBeVisible();
      const capture = async (name: string) => {
        if (locale === 'zh-CN' && process.env.GLASS_SCREENSHOTS) await page.screenshot({ path: `${process.env.GLASS_SCREENSHOTS}/${name}-${width}.png` });
      };
      if (width > 720) {
        expect(await page.locator('.rail').boundingBox()).toEqual({ x: 16, y: 16, width: 72, height: height - 32 });
        expect(await page.locator('#nav a').first().boundingBox()).toEqual({ x: 23, y: 88, width: 58, height: 56 });
        await expect(page.locator('#deck')).toHaveCSS('height', '56px');
        await expect(page.locator('#deck')).not.toHaveCSS('background-color', 'rgba(0, 0, 0, 0)', { timeout: 500 });
        expect(await page.locator('#page').boundingBox()).toMatchObject({ x: 100, y: 72, width: width - 116 });
      }
      await capture('overview');
      const trigger = page.locator('#menu');
      await trigger.click();
      const dialog = page.getByRole('dialog');
      await expect(dialog.locator('input[type=search]')).toBeFocused();
      const rect = (await dialog.boundingBox())!;
      expect(rect).toMatchObject({ width: 336, height: 360 });
      if (width > 720) {
        const anchor = (await trigger.boundingBox())!;
        expect(rect.y).toBe(62);
        expect(rect.x + 168).toBeCloseTo(anchor.x + anchor.width / 2);
      }
      expect(await dialog.evaluate(el => el.scrollWidth <= el.clientWidth && el.scrollHeight <= el.clientHeight)).toBe(true);
      await capture('menu');
      await page.mouse.click(4, 4);
      await expect(dialog).toBeHidden();
      const links = page.locator('#nav a');
      await expect(links).toHaveCount(13);
      for (const link of await links.all()) {
        await link.click();
        await expect(link).toHaveAttribute('aria-current', 'page');
        await expect(page.locator('#page h1')).toBeVisible();
        expect.soft(await page.evaluate(() => document.documentElement.scrollWidth), await link.getAttribute('href') ?? '').toBe(width);
      }
    });
  });
}

for (const colorScheme of ['dark', 'light'] as const) {
  test.describe(`Tern ${colorScheme}`, () => {
    test.use({ colorScheme, viewport: { width: 1220, height: 800 } });
    test('scheme and brightness persist independently', async ({ page, consoleUrl }) => {
      await page.goto(`${consoleUrl}#overview`);
      const colors = new Set<string>();
      for (const id of ['anthracite', 'cyberpunk', 'lagoon', 'amber', 'default']) {
        await page.locator('#menu').click();
        const select = page.getByRole('combobox', { name: '配色方案' });
        await expect(select).toBeVisible();
        await select.selectOption(id);
        await page.reload();
        await expect(page.locator('html')).toHaveAttribute('data-scheme', id);
        await expect(page.locator('html')).toHaveAttribute('data-theme', colorScheme);
        await expect(page.locator('.overview-card').first()).toBeVisible();
        colors.add(await page.locator('body').evaluate(el => getComputedStyle(el).backgroundColor));
        if (process.env.GLASS_SCREENSHOTS) await page.screenshot({ path: `${process.env.GLASS_SCREENSHOTS}/${id}-${colorScheme}.png` });
      }
      expect(colors.size).toBe(5);
    });
  });
}
