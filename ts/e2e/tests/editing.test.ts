import { expect, type Locator, type Page, test } from '@playwright/test';
import {
    button,
    confirm,
    create,
    createProfession,
    createSpace,
    field,
    send,
    startAgent,
    uniqueName,
} from './helpers.ts';

const notSaved = (page: Page) => page.getByText('Not saved yet', { exact: true });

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

test('what is typed into a profession while it is saved stays', async ({ page }) => {
    const { profession, remove } = await createProfession(page);
    const path = `/professions/${profession.id}`;
    await page.goto(path);
    await typeWhileSaving(page, field(page, 'Description'), 'Save');
    await expect
        .poll(() => send(page, 'GET', path))
        .toMatchObject({ version: 3, description: 'sent, and typed while saving' });
    await remove();
});

test('what is typed into a memory file while it is saved stays', async ({ page }) => {
    const store = await create(page, '/memory-stores', { name: uniqueName() });
    const file = `/memory-stores/${store.id}/memory?path=notes.md`;
    await send(page, 'PUT', file, { content: 'old' });
    await page.goto(`/memory/${store.id}?path=notes.md`);
    await typeWhileSaving(page, field(page, 'Content'), 'Save');
    await expect.poll(() => send(page, 'GET', file)).toMatchObject({ content: 'sent, and typed while saving' });
    await send(page, 'DELETE', `/memory-stores/${store.id}`);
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

test('two people change an environment at the same time', async ({ page }) => {
    const networking = { type: 'unrestricted' };
    const environment = await create(page, '/environments', { name: uniqueName(), networking });
    const path = `/environments/${environment.id}`;
    await changeTogether(page, path);
    await send(page, 'DELETE', path);
});

test('two people change a profession at the same time, and an old version comes back', async ({ page }) => {
    const { profession, remove } = await createProfession(page);
    const path = `/professions/${profession.id}`;
    const { version, ...spec } = await send(page, 'GET', path);
    await page.goto(path);
    await field(page, 'Description').fill('My text');
    await send(page, 'PUT', path, { ...spec, based_on: version, system: 'Their instructions' });

    await button(page, 'Save').click();
    await button(page, 'Take over changes').click();
    await expect(field(page, 'Description')).toHaveValue('My text');
    await expect(page.getByRole('region', { name: 'System prompt' }).getByRole('textbox')).toHaveValue(
        'Their instructions'
    );
    await button(page, 'Save').click();
    await expect(page.getByText('Saved version 3').first()).toBeVisible();

    await button(page, 'Versions').click();
    const first = page.getByRole('row').filter({ hasText: 'First version' });
    await first.getByRole('button', { name: 'Restore as new version' }).click();
    await confirm(page, 'Restore as new version');
    await expect(page.getByText('Restored version 1').first()).toBeVisible();
    const restored = await send(page, 'GET', path);
    expect(restored.version).toBe(4);
    expect(restored.description ?? null).toBeNull();
    expect(restored.system ?? '').toBe('');
    await remove();
});

test('two people change the setup of an agent at the same time', async ({ page }) => {
    const { profession, remove } = await createProfession(page);
    const agent = await startAgent(page, profession.id, profession.name, 'Look at the gateway.');
    const path = `/agents/${agent.id}`;
    await page.goto(`${path}/setup`);
    const prompt = page.getByRole('region', { name: 'System prompt' });
    await prompt.getByRole('combobox').selectOption('Only what is set here');
    await prompt.getByRole('textbox', { name: 'Text' }).fill('Mine');
    const { revision } = await send(page, 'GET', `${path}/setup`);
    const name = uniqueName();
    await send(page, 'PUT', path, { based_on: revision, name, deviations: { reads_histories: true } });

    await button(page, 'Save').click();
    await button(page, 'Take over changes').click();
    await expect(field(page, 'Name')).toHaveValue(name);
    await button(page, 'Save').click();
    await expect(page.getByText(`Saved ${name}`).first()).toBeVisible();
    const system = { type: 'override', text: 'Mine' };
    expect(await send(page, 'GET', path)).toMatchObject({ name, deviations: { system, reads_histories: true } });
    // the own change is no one else's
    await expect(notSaved(page)).toBeHidden();
    await expect(button(page, 'Take over changes')).toBeHidden();

    await send(page, 'DELETE', path);
    await remove();
});

test('two people change a workspace at the same time', async ({ page }) => {
    const { space, remove } = await createSpace(page);
    const path = `/spaces/${space.id}`;
    await page.goto(`/workspaces/${space.id}`);
    const days = page.getByRole('spinbutton', { name: 'Days until unused agents are deleted' });
    await days.fill('30');
    const mcp_servers = ['https://mcp.example.com/mcp'];
    await send(page, 'PUT', path, { name: space.name, retention_days: 90, mcp_servers, based_on: space.revision });

    await button(page, 'Save').click();
    await button(page, 'Take over changes').click();
    await expect(field(page, 'Allowed MCP servers')).toHaveValue(mcp_servers.join());
    await expect(days).toHaveValue('30');
    await button(page, 'Save').click();
    await expect(page.getByText(`Saved ${space.name}`).first()).toBeVisible();
    const { data } = await send(page, 'GET', '/spaces');
    expect(data.find(({ id }: { id: string }) => id === space.id)).toMatchObject({ mcp_servers, retention_days: 30 });
    await remove();
});

/** A skill of one file. */
function skillFiles(name: string, text: string) {
    const content = Buffer.from(`---\nname: ${name}\ndescription: Reports\n---\n${text}\n`).toString('base64');
    return [{ path: 'SKILL.md', content }];
}

test('an old version of a skill comes back as a new one', async ({ page }) => {
    const name = uniqueName();
    const skill = await create(page, '/skills', { files: skillFiles(name, 'The first text.') });
    await send(page, 'PUT', `/skills/${skill.id}`, { based_on: 1, files: skillFiles(name, 'The second text.') });
    await page.goto(`/skills/${skill.id}`);
    await expect(page.getByText('The second text.')).toBeVisible();
    await expect(button(page, 'Restore as new version')).toBeHidden();
    await page.getByRole('combobox', { name: 'Version' }).selectOption('1');
    await expect(page.getByText('The first text.')).toBeVisible();
    await button(page, 'Restore as new version').click();
    await confirm(page, 'Restore as new version');
    await expect(page.getByText('Restored version 1').first()).toBeVisible();
    await expect(page.getByRole('combobox', { name: 'Version' })).toHaveValue('3');
    await expect(page.getByText('The first text.')).toBeVisible();
    await send(page, 'DELETE', `/skills/${skill.id}`);
});

test('an old version of a profession comes back without what was deleted since', async ({ page }) => {
    const { profession, remove } = await createProfession(page);
    const path = `/professions/${profession.id}`;
    const skill = await create(page, '/skills', { files: skillFiles(uniqueName(), 'Count.') });
    const store = await create(page, '/memory-stores', { name: uniqueName() });
    const { version, ...spec } = await send(page, 'GET', path);
    const memory = [{ memory_store_id: store.id, access: 'read_only' }];
    const full = { ...spec, based_on: version, description: 'Full', skill_ids: [skill.id], memory };
    await send(page, 'PUT', path, full);
    await send(page, 'DELETE', `/skills/${skill.id}`);
    await send(page, 'DELETE', `/memory-stores/${store.id}`);

    await page.goto(`${path}/versions`);
    const row = page.getByRole('row').filter({ has: page.getByRole('cell', { name: '2', exact: true }) });
    await row.getByRole('button', { name: 'Restore as new version' }).click();
    await expect(page.getByText('Deleted since, and left out: 1 skill, 1 memory store.')).toBeVisible();
    await confirm(page, 'Restore as new version');
    await expect(page.getByText('Restored version 2').first()).toBeVisible();
    const restored = await send(page, 'GET', path);
    expect(restored.description).toBe('Full');
    expect([...(restored.skill_ids ?? []), ...(restored.memory ?? [])]).toEqual([]);
    await remove();
});
