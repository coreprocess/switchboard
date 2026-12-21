import { expect, type Page, test } from '@playwright/test';

const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });
const field = (page: Page, name: string) => page.getByRole('textbox', { name, exact: true });

async function archive(page: Page, path: string, list: string) {
    await page.goto(path);
    await button(page, 'Archive').click();
    await page.getByRole('alertdialog').getByRole('button', { name: 'Archive' }).click();
    await expect(page).toHaveURL(new RegExp(`${list}$`));
}

test('from an environment to a session, which waits for its first message', async ({ page }) => {
    const name = `e2e-${Date.now()}`;

    await page.goto('/environments/new');
    await field(page, 'Name').fill(name);
    await button(page, 'Create').click();
    await expect(page).toHaveURL(/\/environments\/env_/);
    const environment = new URL(page.url()).pathname;

    await page.goto('/agents/new');
    await field(page, 'Name').fill(name);
    await page.getByRole('combobox', { name: 'Model' }).selectOption({ index: 1 });
    await button(page, 'Create agent').click();
    await expect(page).toHaveURL(/\/agents\/agent_/);
    const agent = new URL(page.url()).pathname;

    await test.step('two people change the agent at the same time', async () => {
        const { version, ...spec } = await (await page.request.get(`/v1${agent}`)).json();
        await field(page, 'Description').fill('My text');
        const other = { data: { ...spec, version, system: 'Their instructions' } };
        expect((await page.request.put(`/v1${agent}`, other)).ok()).toBe(true);
        await button(page, 'Save as new version').click();
        await button(page, 'Take over version 2').click();
        await expect(field(page, 'Description')).toHaveValue('My text');
        await expect(page.getByRole('textbox', { name: /What the agent is for/ })).toHaveValue('Their instructions');
        await button(page, 'Save as new version').click();
        await expect(page.getByText('Saved as version 3').first()).toBeVisible();
    });

    await page.goto('/deployments/new');
    await field(page, 'Name').fill(name);
    await page.getByRole('combobox', { name: 'Agent', exact: true }).selectOption({ label: name });
    await page.getByRole('combobox', { name: 'Environment' }).selectOption({ label: name });
    const forLocalAgents = page.getByRole('switch', { name: 'Local agents can talk to this deployment' });
    await expect(forLocalAgents).not.toBeChecked();
    await forLocalAgents.check();
    await button(page, 'Create').click();
    await expect(page).toHaveURL(/\/deployments\/depl_/);
    const deployment = new URL(page.url()).pathname;
    const stored = await (await page.request.get(`/v1${deployment}`)).json();
    expect(stored.for_local_agents).toBe(true);

    await button(page, 'Start session').click();
    await button(page, 'Start').click();
    await expect(page.getByText('The session waits for its first message.')).toBeVisible();
    await button(page, 'End session').click();
    await page.getByRole('alertdialog').getByRole('button', { name: 'End session' }).click();
    await expect(page.getByText('This session has ended.', { exact: false })).toBeVisible();

    await archive(page, deployment, '/deployments');
    await archive(page, agent, '/agents');
    await archive(page, environment, '/environments');
});
