import { AxeBuilder } from '@axe-core/playwright';
import { expect, test } from '@playwright/test';

const AREAS = [
    'Sessions',
    'Agents',
    'Deployments',
    'Environments',
    'Vaults',
    'Memory',
    'Skills',
    'Models',
    'Workspaces',
];
const FORMS = ['/agents/new', '/deployments/new', '/environments/new'];

for (const colorScheme of ['light', 'dark'] as const) {
    test.describe(colorScheme, () => {
        test.use({ colorScheme });

        test('every area opens and is accessible', async ({ page }) => {
            await page.goto('/');
            for (const area of AREAS) {
                await page.getByRole('link', { name: area, exact: true }).click();
                await expect(page.getByRole('heading', { level: 1, name: area })).toBeVisible();
                await expect(page.getByText('Loading', { exact: true })).toBeHidden();
                expect(await violations(page), area).toEqual([]);
            }
        });

        test('the forms are accessible', async ({ page }) => {
            for (const path of FORMS) {
                await page.goto(path);
                await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
                expect(await violations(page), path).toEqual([]);
            }
            await page.goto('/workspaces');
            await page.getByRole('table', { name: 'Workspaces' }).getByRole('link').first().click();
            await expect(page.getByRole('region', { name: 'Members' })).toBeVisible();
            await expect(page.getByText('Loading', { exact: true })).toBeHidden();
            expect(await violations(page), 'a workspace').toEqual([]);
        });
    });
}

test('nothing is wider than a narrow window', async ({ page }) => {
    await page.setViewportSize({ width: 400, height: 800 });
    for (const path of ['/sessions', '/models', ...FORMS]) {
        await page.goto(path);
        await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
        const excess = await page.getByRole('main').evaluate((main) => main.scrollWidth - main.clientWidth);
        expect(excess, path).toBe(0);
    }
});

async function violations(page: ConstructorParameters<typeof AxeBuilder>[0]['page']) {
    const { violations: found } = await new AxeBuilder({ page })
        .withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
        // Fluent UI's invisible elements that catch the focus at the edges of the page
        .exclude('[data-tabster-dummy]')
        .analyze();
    return found.map(({ id, nodes }) => `${id}: ${nodes.map(({ target }) => target.join(' ')).join(', ')}`);
}
