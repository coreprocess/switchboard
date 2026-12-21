import { expect, type Page, test } from '@playwright/test';

const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });
const field = (page: Page, name: string) => page.getByRole('textbox', { name, exact: true });

test('a workspace gets its servers and a member, is looked at, and goes again', async ({ page }) => {
    const name = `e2e-${Date.now()}`;
    const me = await (await page.request.get('/v1/me')).json();

    await page.goto('/workspaces');
    await button(page, 'New workspace').click();
    await field(page, 'Name').fill(name);
    await button(page, 'Create').click();
    await expect(page).toHaveURL(/\/workspaces\/space_/);
    const space = new URL(page.url()).pathname.split('/').pop();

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
    const stored = await (await page.request.get(`/v1/spaces/${space}/members`)).json();
    expect(stored.data).toEqual([
        { ...me, role: undefined, run: true, read_all: false, continue_all: false, configure: false },
    ]);
    const saved = await (await page.request.get('/v1/spaces')).json();
    const servers = saved.data.find(({ id }: { id: string }) => id === space).mcp_servers;
    expect(servers).toEqual(['https://mcp.example.com/mcp']);

    // the pages show the things of the workspace that is chosen
    await page.goto('/agents');
    await page.getByRole('combobox', { name: 'Workspace' }).click();
    await page.getByRole('option', { name, exact: true }).click();
    await expect(page.getByText('There are no agents yet.')).toBeVisible();

    await page.goto(`/workspaces/${space}`);
    await members.getByRole('button', { name: 'Remove' }).click();
    await page.getByRole('alertdialog').getByRole('button', { name: 'Remove' }).click();
    await expect(members.getByText('Nobody but the administrators can use this workspace yet.')).toBeVisible();
    await button(page, 'Delete').click();
    await page.getByRole('alertdialog').getByRole('button', { name: 'Delete' }).click();
    await expect(page).toHaveURL(/\/workspaces$/);
    await expect(page.getByRole('link', { name, exact: true })).toBeHidden();
});

test('the pages offer what the rights in the workspace cover', async ({ page }) => {
    const me = await (await page.request.get('/v1/me')).json();
    const spaces = await (await page.request.get('/v1/spaces')).json();
    const areas = () => page.getByRole('navigation').getByRole('link');
    const none = { run: false, read_all: false, continue_all: false, configure: false };
    let rights: Record<string, boolean> | undefined = { ...none, run: true };
    await page.route('**/v1/me', (route) => route.fulfill({ json: { ...me, role: 'user' } }));
    await page.route('**/v1/spaces', (route) =>
        route.fulfill({ json: { data: rights === undefined ? [] : [{ ...spaces.data[0], rights }] } })
    );

    await page.goto('/deployments');
    await expect(page.getByRole('heading', { level: 1, name: 'Deployments' })).toBeVisible();
    await expect(areas()).toHaveText(['Sessions', 'Deployments', 'Models']);
    await expect(button(page, 'New deployment')).toBeHidden();

    rights = { ...none, read_all: true };
    await page.goto('/sessions');
    await expect(page.getByRole('heading', { level: 1, name: 'Sessions' })).toBeVisible();
    await expect(areas()).toHaveText(['Sessions', 'Deployments', 'Memory', 'Models']);
    await expect(button(page, 'Start session')).toBeHidden();

    rights = { ...none, configure: true };
    await page.goto('/deployments');
    await expect(button(page, 'New deployment')).toBeVisible();
    await expect(areas()).toHaveText([
        'Sessions',
        'Agents',
        'Deployments',
        'Environments',
        'Vaults',
        'Memory',
        'Skills',
        'Models',
    ]);
    // what leaves Switchboard through local agents stays with administrators
    await page.goto('/deployments/new');
    await expect(page.getByRole('switch', { name: 'Local agents can talk to this deployment' })).toBeDisabled();

    rights = undefined;
    await page.goto('/sessions');
    await expect(page.getByRole('heading', { level: 1, name: 'No workspace yet' })).toBeVisible();
    await expect(areas()).toHaveText(['Models']);
});
