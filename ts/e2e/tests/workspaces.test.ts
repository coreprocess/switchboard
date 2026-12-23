import { expect, test } from '@playwright/test';
import { button, confirm, field, firstSpace, send, spaceChoice, uniqueName } from './helpers.ts';

test('a workspace gets its servers and a member, is looked at, and goes again', async ({ page }) => {
    const name = uniqueName();
    const me = await send(page, 'GET', '/me');

    await page.goto('/workspaces');
    await button(page, 'New workspace').click();
    await field(page, 'Name').fill(name);
    await button(page, 'Create').click();
    await expect(page).toHaveURL(/\/workspaces\/space_/);
    const space = new URL(page.url()).pathname.split('/').pop();

    await page.getByRole('spinbutton', { name: 'Days until unused agents are deleted' }).fill('30');
    await field(page, 'Allowed MCP servers').fill('https://mcp.example.com/mcp\n\n');
    await button(page, 'Save').click();
    await expect(page.getByText(`Saved ${name}`).first()).toBeVisible();

    const members = page.getByRole('region', { name: 'Members' });
    await members.getByRole('combobox', { name: 'Add a member' }).selectOption({ label: me.name });
    const reads = members.getByRole('checkbox', { name: `${me.name}: Read everything` });
    const continues = members.getByRole('checkbox', { name: `${me.name}: Continue everything` });
    await expect(members.getByRole('checkbox', { name: `${me.name}: Run agents` })).toBeChecked();
    // the boxes show what the server has stored, so they change a moment after the click
    await continues.click();
    await expect(continues).toBeChecked();
    await expect(reads).toBeChecked();
    await reads.click();
    await expect(continues).not.toBeChecked();
    const stored = await send(page, 'GET', `/spaces/${space}/members`);
    expect(stored.data).toEqual([
        { ...me, role: undefined, run: true, read_all: false, continue_all: false, configure: false },
    ]);
    const { data: spaces } = await send(page, 'GET', '/spaces');
    expect(spaces.find(({ id }: { id: string }) => id === space)).toMatchObject({
        mcp_servers: ['https://mcp.example.com/mcp'],
        retention_days: 30,
    });

    // the pages show the things of the workspace that is chosen
    await page.goto('/professions');
    // whoever creates a workspace goes on in it
    await expect(spaceChoice(page)).toHaveText(name);
    await expect(page.getByText('There are no professions in this workspace yet.')).toBeVisible();

    await page.goto(`/workspaces/${space}`);
    await members.getByRole('button', { name: 'Remove' }).click();
    await confirm(page, 'Remove');
    await expect(members.getByText('Nobody but the administrators can use this workspace yet.')).toBeVisible();
    await button(page, 'Delete').click();
    await confirm(page, 'Delete');
    await expect(page).toHaveURL(/\/workspaces$/);
    await expect(page.getByRole('link', { name, exact: true })).toBeHidden();
});

test('the pages offer what the rights in the workspace cover', async ({ page }) => {
    const me = await send(page, 'GET', '/me');
    const space = await firstSpace(page);
    const areas = () => page.getByRole('navigation').getByRole('link');
    const none = { run: false, read_all: false, continue_all: false, configure: false };
    let rights: Record<string, boolean> | undefined = { ...none, run: true };
    await page.route('**/v1/me', (route) => route.fulfill({ json: { ...me, role: 'user' } }));
    await page.route('**/v1/spaces', (route) =>
        route.fulfill({ json: { data: rights === undefined ? [] : [{ ...space, rights }] } })
    );
    const title = (name: string) => page.getByRole('heading', { level: 1, name });

    // whoever may only start agents sees what there is to start, and the agents
    await page.goto('/professions');
    await expect(title('Professions')).toBeVisible();
    await expect(areas()).toHaveText(['Agents', 'Professions']);
    await expect(button(page, 'New profession')).toBeHidden();
    await page.goto('/agents');
    await expect(button(page, 'Start an agent')).toBeVisible();
    await expect(page.getByRole('switch', { name: 'Only mine' })).toBeHidden();

    rights = { ...none, read_all: true };
    await page.goto('/agents');
    await expect(title('Agents')).toBeVisible();
    await expect(areas()).toHaveText(['Agents', 'Professions', 'Memory']);
    await expect(button(page, 'Start an agent')).toBeHidden();
    await expect(page.getByRole('switch', { name: 'Only mine' })).toBeVisible();

    rights = { ...none, configure: true };
    await page.goto('/professions');
    await expect(button(page, 'New profession')).toBeVisible();
    await expect(areas()).toHaveText(['Agents', 'Professions', 'Environments', 'Skills', 'Memory', 'Models']);
    // a network without limits stays with administrators
    await page.goto('/environments/new');
    await expect(page.getByRole('radio', { name: 'The whole internet' })).toBeDisabled();

    rights = undefined;
    await page.goto('/agents');
    await expect(title('No workspace yet')).toBeVisible();
    await expect(areas()).toHaveCount(0);
});
