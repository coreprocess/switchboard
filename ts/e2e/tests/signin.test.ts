// Signing in, with the parts of Microsoft Entra ID that the browser talks to played by the test.

import { expect as baseExpect, type Page, type Route, test } from '@playwright/test';

// signing in loads the page three times, which takes the dev server a while
const expect = baseExpect.configure({ timeout: 20_000 });

const ID = '00000000-0000-0000-0000-000000000000';
const CONFIG = { type: 'entra', tenant_id: ID, client_id: ID, scope: `${ID}/.default` };
const DAY_MS = 24 * 60 * 60 * 1000;
const ENDED = { error: 'invalid_grant', error_description: 'The refresh token has expired.' };

const encode = (value: object) => Buffer.from(JSON.stringify(value)).toString('base64url');
const signedIn = (page: Page) => page.getByRole('heading', { level: 1, name: 'Agents' });

/**
 * Lets everyone in who comes to the sign-in page; counts them by how they were asked. Signing in happens in the
 * whole window and with requests of the app, never in a frame: the policy the server sends with the app allows no
 * frame of Microsoft's, so `frames` and `refused` have to stay empty.
 */
async function playEntra(page: Page) {
    const visits: URLSearchParams[] = [];
    const state = { areTokensRefused: false };
    const frames: string[] = [];
    page.on('frameattached', (frame) => frames.push(frame.url() || 'a frame'));
    const refused: string[] = [];
    page.on('console', (message) => {
        if (/content[- ]security[- ]policy/i.test(message.text())) {
            refused.push(message.text());
        }
    });

    const authorize = (route: Route, query: URLSearchParams) => {
        visits.push(query);
        const reply = new URLSearchParams({ code: 'code', state: query.get('state') ?? '' });
        const target = JSON.stringify(`${query.get('redirect_uri')}#${reply}`);
        return route.fulfill({
            contentType: 'text/html',
            body: `<script>location.replace(${target})</script>`,
        });
    };
    const token = (route: Route) => {
        const grant = new URLSearchParams(route.request().postData() ?? '').get('grant_type');
        if (grant === 'refresh_token' || state.areTokensRefused) {
            return route.fulfill({ status: 400, json: ENDED });
        }
        const claims = {
            aud: ID,
            iss: `https://login.microsoftonline.com/${ID}/v2.0`,
            tid: ID,
            oid: ID,
            sub: 'ada',
            name: 'Ada',
            preferred_username: 'ada@example.com',
            nonce: visits.at(-1)?.get('nonce'),
        };
        return route.fulfill({
            json: {
                token_type: 'Bearer',
                scope: CONFIG.scope,
                expires_in: 3600,
                access_token: 'access',
                refresh_token: 'refresh',
                id_token: `${encode({ alg: 'none' })}.${encode(claims)}.`,
                client_info: encode({ uid: ID, utid: ID }),
            },
        });
    };

    await page.route('**/v1/sign_in_config', (route) => route.fulfill({ json: CONFIG }));
    await page.route('https://login.microsoftonline.com/**', (route) => {
        const { pathname, searchParams } = new URL(route.request().url());
        if (pathname.endsWith('/authorize')) {
            return authorize(route, searchParams);
        }
        if (pathname.endsWith('/token')) {
            return token(route);
        }
        const base = `https://login.microsoftonline.com/${ID}`;
        return route.fulfill({
            json: {
                issuer: `${base}/v2.0`,
                authorization_endpoint: `${base}/oauth2/v2.0/authorize`,
                token_endpoint: `${base}/oauth2/v2.0/token`,
                jwks_uri: `${base}/discovery/v2.0/keys`,
            },
        });
    });
    return { visits, state, frames, refused };
}

test('a tab that stayed open overnight signs in again when it is reloaded', async ({ page }) => {
    const { visits, frames, refused } = await playEntra(page);
    await page.goto('/agents');
    await expect(signedIn(page)).toBeVisible();
    await page.reload();
    await expect(signedIn(page)).toBeVisible();
    expect(visits).toHaveLength(1);

    await page.clock.setSystemTime(Date.now() + DAY_MS);
    await page.reload();
    await expect.poll(() => visits.length).toBe(2);
    await expect(signedIn(page)).toBeVisible();
    expect(visits).toHaveLength(2);
    expect({ frames, refused }).toEqual({ frames: [], refused: [] });
});

test('an account that the server refuses can be exchanged for another one', async ({ page }) => {
    const { visits, frames, refused } = await playEntra(page);
    const refusal = { error: { type: 'permission_error', message: 'You have no role in Switchboard.' } };
    await page.route('**/v1/me', (route) => route.fulfill({ status: 403, json: refusal }));
    await page.goto('/agents');
    await expect(page.getByText('You have no role in Switchboard.')).toBeVisible();
    expect(visits).toHaveLength(1);

    await page.unroute('**/v1/me');
    await page.getByRole('button', { name: 'Use another account' }).click();
    await expect(signedIn(page)).toBeVisible();
    expect(visits.at(-1)?.get('prompt')).toBe('select_account');
    expect({ frames, refused }).toEqual({ frames: [], refused: [] });
});

test('the sign-in to an MCP server is finished by who comes back without being signed in', async ({ page }) => {
    const { visits } = await playEntra(page);
    const results: unknown[] = [];
    await page.route('**/v1/credential_sign_ins', (route) => {
        results.push(route.request().postDataJSON());
        const error = { type: 'invalid_request_error', message: 'The server refused the code.' };
        return route.fulfill({ status: 400, json: { error } });
    });
    // both sign-ins hand over a `code` and a `state`; Entra's must not get the server's, nor the other way round
    const back = new URLSearchParams({ code: 'of the server', state: 'started here', iss: 'https://mcp.example.com' });
    await page.goto(`/oauth/callback?${back}`);
    await expect(page.getByText('The server refused the code.')).toBeVisible();
    expect(visits).toHaveLength(1);
    expect(results).toEqual([
        {
            code: 'of the server',
            state: 'started here',
            iss: 'https://mcp.example.com',
            error: null,
            error_description: null,
        },
    ]);
});
