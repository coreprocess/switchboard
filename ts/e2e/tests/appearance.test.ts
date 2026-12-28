import { expect, type Page, test } from '@playwright/test';

const LIGHT = 'rgb(255, 255, 255)';
const DARK = 'rgb(41, 41, 41)';

// the system is light; what a person chooses goes against it or back to it
test.use({ colorScheme: 'light' });

/** What the component library puts around the app, in the colours of its theme. */
const app = (page: Page) => page.locator('#root > .fui-FluentProvider');
const html = (page: Page) => page.locator('html');

async function choose(page: Page, appearance: string) {
    await page.getByRole('button', { name: 'Appearance', exact: true }).click();
    await page.getByRole('menuitemradio', { name: appearance, exact: true }).click();
}

test('a person chooses dark against the system, and the browser keeps the choice', async ({ page }) => {
    await page.goto('/');
    await expect(app(page)).toHaveCSS('background-color', LIGHT);

    await choose(page, 'Dark');
    await expect(app(page)).toHaveCSS('background-color', DARK);
    // the page behind the app and what the browser draws itself follow
    await expect(html(page)).toHaveCSS('background-color', DARK);
    await expect(html(page)).toHaveCSS('color-scheme', 'dark');

    await page.reload();
    await expect(app(page)).toHaveCSS('background-color', DARK);
    await page.getByRole('button', { name: 'Appearance', exact: true }).click();
    await expect(page.getByRole('menuitemradio', { name: 'Dark', exact: true })).toBeChecked();
    await page.keyboard.press('Escape');

    await choose(page, 'As the system');
    await expect(app(page)).toHaveCSS('background-color', LIGHT);
    await page.emulateMedia({ colorScheme: 'dark' });
    await expect(app(page)).toHaveCSS('background-color', DARK);
});
