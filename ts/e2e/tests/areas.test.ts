import { AxeBuilder } from '@axe-core/playwright';
import { expect, type Page, test } from '@playwright/test';
import { createProfession, send, startAgent } from './helpers.ts';

const AREAS = ['Agents', 'Professions', 'Environments', 'Skills', 'Memory', 'Models', 'Channels', 'Workspaces'];
const FORMS = ['/agents/new', '/professions/new', '/environments/new'];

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

        test('an agent and what it was started from are accessible', async ({ page }) => {
            const { profession, remove } = await createProfession(page);
            const agent = await startAgent(page, profession.id, profession.name, 'Count the errors.');
            const start = `/agents/new?profession=${profession.id}`;
            const versions = `/professions/${profession.id}/versions`;
            for (const path of [`/agents/${agent.id}`, `/agents/${agent.id}/setup`, versions, start]) {
                await page.goto(path);
                await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
                await expect(page.getByText('Loading', { exact: true })).toBeHidden();
                expect(await violations(page), path).toEqual([]);
            }
            await page.getByRole('button', { name: 'Let it differ from the profession' }).click();
            await expect(page.getByRole('region', { name: 'System prompt' })).toBeVisible();
            expect(await violations(page), 'the deviations').toEqual([]);
            await send(page, 'DELETE', `/agents/${agent.id}`);
            await remove();
        });
    });
}

test('nothing is wider than a narrow window', async ({ page }) => {
    await page.setViewportSize({ width: 400, height: 800 });
    const { profession, remove } = await createProfession(page);
    const agent = await startAgent(page, profession.id, profession.name, 'Count the errors.');
    for (const path of ['/agents', `/agents/${agent.id}`, `/agents/${agent.id}/setup`, '/models', ...FORMS]) {
        await page.goto(path);
        await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
        const excess = await page.getByRole('main').evaluate((main) => main.scrollWidth - main.clientWidth);
        expect(excess, path).toBe(0);
    }
    await send(page, 'DELETE', `/agents/${agent.id}`);
    await remove();
});

test('an address without anything leads back', async ({ page }) => {
    await page.goto('/nothing/here');
    await expect(page.getByRole('heading', { level: 1, name: 'Page not found' })).toBeVisible();
    await expect(page.getByRole('navigation').getByRole('link', { name: 'Skills' })).toBeVisible();
    for (const area of ['Agents', 'Professions', 'Environments', 'Skills', 'Memory']) {
        await page.goto(`/${area.toLowerCase()}/missing`);
        await expect(page.getByRole('heading', { level: 1, name: 'Not found' })).toBeVisible();
        await page.getByRole('link', { name: `Go to the list: ${area}` }).click();
        await expect(page.getByRole('heading', { level: 1, name: area })).toBeVisible();
    }
});

async function violations(page: Page) {
    const { violations: found } = await new AxeBuilder({ page })
        .withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
        // Fluent UI's invisible elements that catch the focus at the edges of the page
        .exclude('[data-tabster-dummy]')
        .analyze();
    return found.map(({ id, nodes }) => `${id}: ${nodes.map(({ target }) => target.join(' ')).join(', ')}`);
}
