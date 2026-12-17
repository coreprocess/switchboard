import { expect, type Page, test } from '@playwright/test';

const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });
const field = (page: Page, name: string) => page.getByRole('textbox', { name, exact: true });
const notSaved = (page: Page) => page.getByText('Not saved yet', { exact: true });

const uniqueName = () => `e2e-${crypto.randomUUID()}`;

/** Sends a request past the page, like someone else. */
async function send(page: Page, method: 'GET' | 'POST' | 'PUT', path: string, data?: object) {
    const response = await page.request.fetch(`/v1${path}`, { method, data });
    expect(response.ok(), `${method} ${path}: ${response.status()}`).toBe(true);
    return response.status() === 204 ? undefined : response.json();
}

/** Two people change the description; the other one also changes the name. */
async function changeTogether(page: Page, path: string) {
    const { updated_at: seen, ...spec } = await send(page, 'GET', path);
    await page.goto(path);
    await field(page, 'Description').fill('Mine');
    const theirs = { ...spec, name: `${spec.name}-renamed`, description: 'Theirs' };
    await send(page, 'PUT', path, { ...theirs, expected_updated_at: seen });

    await button(page, 'Save').click();
    await button(page, 'Take over changes').click();
    await expect(field(page, 'Name')).toHaveValue(theirs.name);
    await expect(field(page, 'Description')).toHaveValue('Mine');
    await expect(page.getByText('You both changed: Description.')).toBeVisible();
    expect(await send(page, 'GET', path)).toMatchObject({ description: 'Theirs' });

    await button(page, 'Save').click();
    await expect(page.getByText(`Saved ${theirs.name}`).first()).toBeVisible();
    expect(await send(page, 'GET', path)).toMatchObject({ name: theirs.name, description: 'Mine' });
    // the own change is no one else's: the next one is saved right away
    await field(page, 'Description').fill('Mine again');
    await button(page, 'Save').click();
    await expect(notSaved(page)).toBeHidden();
    await expect.poll(() => send(page, 'GET', path)).toMatchObject({ description: 'Mine again' });
}

test('two people change an environment and a deployment at the same time', async ({ page }) => {
    const name = uniqueName();
    const agent = await send(page, 'POST', '/agents', { name, model: { id: 'any' } });
    const config = { networking: { type: 'unrestricted' } };
    const environment = await send(page, 'POST', '/environments', { name, config });
    const spec = { name, agent: { id: agent.id }, environment_id: environment.id };
    const deployment = await send(page, 'POST', '/deployments', spec);
    const paths = [`/deployments/${deployment.id}`, `/environments/${environment.id}`];
    for (const path of paths) {
        await changeTogether(page, path);
    }
    for (const path of [...paths, `/agents/${agent.id}`]) {
        await send(page, 'POST', `${path}/archive`);
    }
});
