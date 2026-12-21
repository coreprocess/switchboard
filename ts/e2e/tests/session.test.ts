import { expect, test } from '@playwright/test';

const NOW = new Date().toISOString();
/** Starting a real session would need a model. */
const SESSION = {
    id: 'sesn_example',
    status: 'idle',
    agent: { name: 'ops', model: { id: 'any' } },
    environment_id: 'env_example',
    environment: { networking: { type: 'unrestricted' } },
    vault_ids: [],
    resources: [],
    usage: { list_cost_usd: 0 },
    metadata: {},
    created_at: NOW,
    updated_at: NOW,
};

test('a session appears as soon as its log can be loaded', async ({ page }) => {
    let isServerBusy = true;
    const spaces = await (await page.request.get('/v1/spaces')).json();
    const session = { ...SESSION, space_id: spaces.data[0].id };
    await page.route('**/v1/sessions/sesn_example', (route) => route.fulfill({ json: session }));
    await page.route('**/v1/sessions/sesn_example/events?*', (route) =>
        isServerBusy ? route.fulfill({ status: 503 }) : route.fulfill({ json: { data: [] } })
    );
    await page.route('**/v1/sessions/sesn_example/events/stream?*', (route) =>
        route.fulfill({ contentType: 'text/event-stream', body: '' })
    );
    const isLost = page.getByText('The connection is lost; trying again.');

    await page.goto('/sessions/sesn_example');
    await expect(isLost).toBeVisible();
    isServerBusy = false;
    await expect(page.getByText('The session waits for its first message.')).toBeVisible();
    await expect(isLost).toBeHidden();
});
