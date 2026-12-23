import { expect, test } from '@playwright/test';
import { button, confirm, createProfession, field, modelId, send, uniqueName } from './helpers.ts';

test('from an environment to an agent, which is deleted again', async ({ page }) => {
    const name = uniqueName();

    await page.goto('/environments/new');
    await field(page, 'Name').fill(name);
    await button(page, 'Create').click();
    await expect(page).toHaveURL(/\/environments\/env_/);
    const environment = new URL(page.url()).pathname;

    await test.step('the environment gets a credential', async () => {
        const credentials = page.getByRole('region', { name: 'Credentials' }).first();
        await expect(credentials.getByText('This environment has no credentials yet.')).toBeVisible();
        await credentials.getByRole('button', { name: 'New credential' }).click();
        const dialog = page.getByRole('alertdialog');
        await dialog.getByRole('radio', { name: 'Variable for scripts' }).check();
        await dialog.getByRole('textbox', { name: 'Name' }).fill('logs');
        await dialog.getByRole('textbox', { name: 'Variable' }).fill('LOGS_TOKEN');
        await dialog.getByRole('textbox', { name: 'Hosts that may receive the secret' }).fill('logs.example.com');
        await dialog.getByRole('button', { name: 'Add' }).click();
        const row = credentials.getByRole('row', { name: /logs/ });
        await expect(row.getByText('Needs attention')).toBeVisible();
        await row.getByRole('button', { name: 'Set secret' }).click();
        await dialog.getByRole('textbox', { name: 'Value' }).fill('one');
        await dialog.getByRole('button', { name: 'Store' }).click();
        await expect(row.getByText('Ready')).toBeVisible();

        // a new host does not get the secret that was entered for others
        await row.getByRole('button', { name: 'Change logs' }).click();
        await dialog
            .getByRole('textbox', { name: 'Hosts that may receive the secret' })
            .fill('logs.example.com\napi.example.com');
        await expect(dialog.getByText('The secret was not entered for api.example.com.')).toBeVisible();
        await dialog.getByRole('button', { name: 'Save' }).click();
        await expect(dialog.getByText('A host was added.')).toBeVisible();
        await dialog.getByRole('button', { name: 'Cancel' }).click();
        await expect(row.getByText('Needs attention')).toBeVisible();
    });

    await page.goto('/professions/new');
    await field(page, 'Name').fill(name);
    await page.getByRole('combobox', { name: 'Model' }).selectOption(await modelId(page));
    await page.getByRole('combobox', { name: 'Environment' }).selectOption({ label: name });
    const reachable = page.getByRole('switch', { name: 'Reachable over MCP' });
    await expect(reachable).not.toBeChecked();
    await reachable.check();
    await button(page, 'Create').click();
    await expect(page).toHaveURL(/\/professions\/prof_/);
    const profession = new URL(page.url()).pathname;
    expect(await send(page, 'GET', profession)).toMatchObject({
        environment_id: environment.split('/').pop(),
        reachable_over_mcp: true,
    });

    await button(page, 'Start an agent').click();
    await field(page, 'Message').fill('Count the errors of the last night.');
    await page
        .locator('input[type=file]')
        .setInputFiles({ name: 'errors.csv', mimeType: 'text/csv', buffer: Buffer.from('hour,errors\n') });
    await button(page, 'Start').click();
    await expect(page).toHaveURL(/\/agents\/agent_/);
    const agent = new URL(page.url()).pathname;
    const log = page.getByRole('log', { name: 'Conversation' });
    await expect(log.getByText('Count the errors of the last night.')).toBeVisible();
    await expect(log.getByText('errors.csv')).toBeVisible();

    await test.step('the agent gets another message, with Enter', async () => {
        await field(page, 'Message to the agent').fill('And those of today.');
        await page.keyboard.press('Enter');
        await expect(log.getByText('And those of today.')).toBeVisible();
        await expect(field(page, 'Message to the agent')).toHaveValue('');
    });

    await test.step('the crew gets a budget of its own', async () => {
        const details = page.getByRole('complementary', { name: 'Details' });
        await details.getByRole('button', { name: 'Change the budget' }).click();
        const dialog = page.getByRole('alertdialog');
        await dialog.getByRole('combobox', { name: 'Budget of the crew' }).selectOption('A budget of its own');
        await dialog.getByRole('spinbutton', { name: 'At most, in US dollars' }).fill('3');
        await dialog.getByRole('button', { name: 'Save' }).click();
        await expect(details.getByText('of $3.00', { exact: false })).toBeVisible();
    });

    await page.goto('/agents');
    await expect(page.getByRole('link', { name, exact: true })).toBeVisible();

    await page.goto(agent);
    await button(page, 'Delete').click();
    await confirm(page, 'Delete');
    await expect(page).toHaveURL(/\/agents$/);
    await expect(page.getByRole('link', { name, exact: true })).toBeHidden();

    for (const [path, list] of [
        [profession, '/professions'],
        [environment, '/environments'],
    ] as const) {
        await page.goto(path);
        // the credentials further down have such a button, too
        await button(page, 'Delete').first().click();
        await confirm(page, 'Delete');
        await expect(page).toHaveURL(new RegExp(`${list}$`));
    }
});

test('an agent differs from its profession, and follows it again', async ({ page }) => {
    const { profession, remove } = await createProfession(page);
    const name = uniqueName();
    await page.goto(`/agents/new?profession=${profession.id}`);
    await field(page, 'Message').fill('Count the errors.');
    await field(page, 'Name').fill(name);
    await page.getByRole('button', { name: 'Let it differ from the profession' }).click();
    const prompt = page.getByRole('region', { name: 'System prompt' });
    await prompt.getByRole('combobox', { name: 'Inherited or its own' }).selectOption('Only what is set here');
    await prompt.getByRole('textbox', { name: 'Text' }).fill('Write in short sentences.');
    await button(page, 'Start').click();
    await expect(page).toHaveURL(/\/agents\/agent_/);
    const path = new URL(page.url()).pathname;
    const system = { type: 'override', text: 'Write in short sentences.' };
    expect(await send(page, 'GET', path)).toMatchObject({ name, deviations: { system } });

    await button(page, 'Setup').click();
    await expect(page.getByText('Differs: system prompt')).toBeVisible();
    await button(page, 'Reset system prompt').click();
    await button(page, 'Save').click();
    await expect(page.getByText(`Saved ${name}`).first()).toBeVisible();
    const { deviations } = await send(page, 'GET', path);
    expect(deviations.system ?? null).toBeNull();

    await send(page, 'DELETE', path);
    await remove();
});
