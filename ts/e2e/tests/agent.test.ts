import { expect, type Page, test } from '@playwright/test';
import { button, createProfession, field, send, startAgent } from './helpers.ts';

const CARD = {
    type: 'AdaptiveCard',
    version: '1.5',
    body: [
        { type: 'TextBlock', text: 'Restart the **gateway**?' },
        { type: 'TextBlock', text: '<img src=x onerror=alert(1)> [here](javascript:alert(1))' },
        { type: 'Input.Text', id: 'why', label: 'Reason' },
    ],
    actions: [{ type: 'Action.Submit', title: 'Restart', data: { do: 'restart' } }],
};

/** What only a model could bring about: the agent wants to use a tool, and asks with a card. */
const EVENTS = [
    { id: 'call_old', type: 'call.started', name: 'bash', input: { command: 'uptime' }, needs_approval: false },
    { type: 'call.finished', call_id: 'call_old', content: [{ type: 'text', text: 'up 3 days' }], is_error: false },
    { type: 'agent.text', text: 'The gateway is **slow**.' },
    { type: 'agent.card', card_id: 'card_1', content: CARD, version: 1 },
    { id: 'call_new', type: 'call.started', name: 'bash', input: { command: 'reboot' }, needs_approval: true },
];

/** A real agent whose log is written by the test. */
async function playAgent(page: Page, events: object[] = EVENTS) {
    const { profession, remove } = await createProfession(page);
    const agent = await startAgent(page, profession.id, profession.name, 'Look at the gateway.');
    const created_at = new Date().toISOString();
    const data = events.map((event, index) => ({
        id: `event_${index}`,
        agent_id: agent.id,
        seq: index + 1,
        created_at,
        ...event,
    }));
    await page.route(`**/v1/agents/${agent.id}/events?*`, (route) => {
        const after = Number(new URL(route.request().url()).searchParams.get('after_seq') ?? 0);
        return route.fulfill({ json: { data: data.filter(({ seq }) => seq > after) } });
    });
    await page.route(`**/v1/agents/${agent.id}/stream?*`, (route) =>
        route.fulfill({ contentType: 'text/event-stream', body: '' })
    );
    const forget = async () => {
        await send(page, 'DELETE', `/agents/${agent.id}`);
        await remove();
    };
    return { agent, forget };
}

test('an agent appears as soon as its log can be loaded', async ({ page }) => {
    const { profession, remove } = await createProfession(page);
    const agent = await startAgent(page, profession.id, profession.name, 'Look at the gateway.');
    let isServerBusy = true;
    await page.route(`**/v1/agents/${agent.id}/events?*`, (route) =>
        isServerBusy ? route.fulfill({ status: 503 }) : route.continue()
    );
    const isLost = page.getByText('The connection is lost; trying again.');

    await page.goto(`/agents/${agent.id}`);
    await expect(isLost).toBeVisible();
    isServerBusy = false;
    await expect(page.getByRole('log').getByText('Look at the gateway.')).toBeVisible();
    await expect(isLost).toBeHidden();

    await send(page, 'DELETE', `/agents/${agent.id}`);
    await remove();
});

test('a person refuses a call and answers a card', async ({ page }) => {
    const { agent, forget } = await playAgent(page);
    const sent: { path: string; body: unknown }[] = [];
    await page.route(/\/(decision|click)$/, (route) => {
        const request = route.request();
        sent.push({ path: new URL(request.url()).pathname, body: request.postDataJSON() });
        return route.fulfill({ status: 204 });
    });
    await page.goto(`/agents/${agent.id}?call=call_new`);

    const approval = page.getByRole('region', { name: 'Approve bash' });
    await expect(approval).toBeFocused();
    await approval.getByRole('textbox', { name: 'Note for the agent' }).fill('Not at night.');
    await approval.getByRole('button', { name: 'Refuse' }).click();
    await expect(approval.getByRole('button', { name: 'Allow' })).toBeDisabled();

    const card = page.getByRole('region', { name: 'Card' });
    await expect(card.locator('strong')).toHaveText('gateway');
    await expect(card.locator('img, a[href^="javascript"]')).toHaveCount(0);
    await card.getByRole('textbox', { name: 'Reason' }).fill('It is slow.');
    await card.getByRole('button', { name: 'Restart' }).click();

    await expect
        .poll(() => sent)
        .toEqual([
            { path: `/v1/agents/${agent.id}/calls/call_new/decision`, body: { allowed: false, note: 'Not at night.' } },
            {
                path: `/v1/agents/${agent.id}/cards/card_1/click`,
                body: { version: 1, data: { do: 'restart', why: 'It is slow.' } },
            },
        ]);
    await forget();
});

test('a link to a call that is over opens it where it happened', async ({ page }) => {
    const { agent, forget } = await playAgent(page);
    await page.goto(`/agents/${agent.id}?call=call_old`);
    await expect(page.getByRole('log').getByText('up 3 days')).toBeVisible();
    await page.goto(`/agents/${agent.id}`);
    await expect(page.getByRole('log').getByText('The gateway is slow.')).toBeVisible();
    await expect(page.getByRole('log').getByText('up 3 days')).toBeHidden();
    await forget();
});

test('an answered card says what was chosen, and minor problems are told calmly', async ({ page }) => {
    const { agent, forget } = await playAgent(page, [
        ...EVENTS,
        {
            type: 'message.received',
            from: { type: 'person', person: { id: 'ada', name: 'Ada' } },
            text: '',
            card: { card_id: 'card_1', data: { do: 'restart', why: 'It is slow.' } },
        },
        {
            type: 'problem',
            kind: 'mcp_connection_failed',
            message: 'The agent goes on without the MCP server “logs”: the server cannot be reached',
            retrying: false,
        },
    ]);
    await page.goto(`/agents/${agent.id}`);
    const card = page.getByRole('region', { name: 'Card' });
    await expect(card.getByText('Answered by Ada: Restart')).toBeVisible();
    await expect(card.getByText('Reason: It is slow.')).toBeVisible();
    await expect(page.getByRole('log').getByText('An MCP server cannot be used.')).toBeVisible();
    await forget();
});

test('a message is gone from the box as soon as it arrived, and is not lost before', async ({ page }) => {
    const { agent, forget } = await playAgent(page);
    await page.goto(`/agents/${agent.id}`);
    const box = field(page, 'Message to the agent');
    await box.fill('And those of today.');
    await page.getByRole('link', { name: 'Professions', exact: true }).click();
    await page.getByRole('alertdialog').getByRole('button', { name: 'Stay' }).click();
    await expect(box).toHaveValue('And those of today.');

    // whatever is read again takes its time
    const held = Promise.withResolvers<void>();
    await page.route('**/v1/**', async (route) => {
        if (route.request().method() === 'GET') {
            await held.promise;
        }
        await route.fallback();
    });
    await box.press('Enter');
    await expect(box).toHaveValue('');
    await box.fill('One more thing.');
    await expect(button(page, 'Send')).toBeEnabled();
    held.resolve();
    await box.fill('');
    await forget();
});

test('an agent that someone else deletes says so', async ({ page }) => {
    const { profession, remove } = await createProfession(page);
    const agent = await startAgent(page, profession.id, profession.name, 'Look at the gateway.');
    await page.goto(`/agents/${agent.id}`);
    await expect(field(page, 'Message to the agent')).toBeVisible();
    await send(page, 'DELETE', `/agents/${agent.id}`);
    await expect(page.getByText('This agent was deleted.')).toBeVisible({ timeout: 30_000 });
    await expect(field(page, 'Message to the agent')).toBeHidden();
    await expect(page.getByText('Deleted', { exact: true })).toBeVisible();
    await page.getByRole('link', { name: 'Go to the agents' }).click();
    await expect(page).toHaveURL(/\/agents$/);
    await remove();
});
