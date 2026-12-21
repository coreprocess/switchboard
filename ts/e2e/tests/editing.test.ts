import { expect, type Locator, type Page, test } from '@playwright/test';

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

/** Makes something in the first workspace. */
async function create(page: Page, path: string, data: object) {
    const spaces = await send(page, 'GET', '/spaces');
    return send(page, 'POST', path, { ...data, space_id: spaces.data[0].id });
}

/** Types into the field after its earlier text was sent, and before the server's answer arrives. */
async function typeWhileSaving(page: Page, input: Locator, save: string) {
    const held = Promise.withResolvers<void>();
    await page.route('**/v1/**', async (route) => {
        if (route.request().method() === 'PUT') {
            await held.promise;
        }
        await route.continue();
    });
    await input.fill('sent');
    const sent = page.waitForRequest((request) => request.method() === 'PUT');
    await button(page, save).click();
    await sent;
    await input.fill('sent, and typed while saving');
    held.resolve();
    await expect(page.getByText(/^Saved /).last()).toBeVisible();
    await expect(input).toHaveValue('sent, and typed while saving');
    await button(page, save).click();
    await expect(button(page, save)).toBeDisabled();
}

test('what is typed into an agent while it is saved stays', async ({ page }) => {
    const agent = await create(page, '/agents', { name: uniqueName(), model: { id: 'any' } });
    await page.goto(`/agents/${agent.id}`);
    await typeWhileSaving(page, field(page, 'Description'), 'Save as new version');
    await expect
        .poll(() => send(page, 'GET', `/agents/${agent.id}`))
        .toMatchObject({
            version: 3,
            description: 'sent, and typed while saving',
        });
    await send(page, 'POST', `/agents/${agent.id}/archive`);
});

test('what is typed into a memory file while it is saved stays', async ({ page }) => {
    const store = await create(page, '/memory_stores', { name: uniqueName() });
    const file = `/memory_stores/${store.id}/memory?path=notes.md`;
    await send(page, 'PUT', file, { content: 'old' });
    await page.goto(`/memory/${store.id}?path=notes.md`);
    await typeWhileSaving(page, field(page, 'Content'), 'Save');
    await expect.poll(() => send(page, 'GET', file)).toMatchObject({ content: 'sent, and typed while saving' });
    await send(page, 'POST', `/memory_stores/${store.id}/archive`);
});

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
    const agent = await create(page, '/agents', { name, model: { id: 'any' } });
    const config = { networking: { type: 'unrestricted' } };
    const environment = await create(page, '/environments', { name, config });
    const spec = { name, agent: { id: agent.id }, environment_id: environment.id };
    const deployment = await create(page, '/deployments', spec);
    const paths = [`/deployments/${deployment.id}`, `/environments/${environment.id}`];
    for (const path of paths) {
        await changeTogether(page, path);
    }
    for (const path of [...paths, `/agents/${agent.id}`]) {
        await send(page, 'POST', `${path}/archive`);
    }
});
