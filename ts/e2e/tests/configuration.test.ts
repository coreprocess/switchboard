// Configuring an MCP server through the page it brings, and what that page can reach: nothing but the web app's
// answers. Needs the server's own copy of the web app (`WEB_URL` names the server, not the dev server): only the
// server sends the policies the frame relies on. The MCP server is played by the test and has to be reachable from
// Switchboard under 127.0.0.1.

import { expect, type Page, type Request, test } from '@playwright/test';
import { BROKEN_GROUP, type DemoServer, startDemoServer, VALIDATE_TOOL } from './configuration/server.ts';
import { confirm, createSpace, send } from './helpers.ts';

const LOADER = '/mcp-view-loader.html';
/** Another spelling of the loader's address, which a browser takes for the address the policy names. */
const RESPELLED_LOADER = LOADER.replace('.', '%2E');
const FRAME = 'iframe[title="Configuration page of the MCP server"]';
/** Where people sign in. The web app talks to it, but no frame of the web app may go there. */
const SIGN_IN = 'https://login.microsoftonline.com';
const CALL = '/mcp_configurations/call';

type Space = { id: string; name: string; revision: number };

let demo: DemoServer;
let space: Space;

test.beforeAll(async ({ browser }) => {
    demo = await startDemoServer();
    const page = await browser.newPage();
    const { id, name, revision } = (await createSpace(page)).space;
    space = await send(page, 'PUT', `/spaces/${id}`, { based_on: revision, name, mcp_servers: [demo.url] });
    await page.close();
});

test.afterAll(async ({ browser }) => {
    const page = await browser.newPage();
    await send(page, 'DELETE', `/spaces/${space.id}`);
    await page.close();
    await demo.close();
});

test.beforeEach(async ({ page }) => {
    demo.state.page = demo.pages.demo;
    demo.state.isRequired = false;
    demo.state.hasPage = true;
    demo.state.checkMs = 0;
    Object.assign(demo.checks, { open: 0, most: 0, givenUp: 0 });
    // the dev server sends no policies: nothing here would prove anything
    const response = await page.goto(`/workspaces/${space.id}`);
    const policy = response?.headers()['content-security-policy'] ?? '';
    test.skip(!policy.includes(LOADER), "needs the server's own copy of the web app");
    // the page has asked for all it shows: a route that a test switches on while the page still asks leaves, in
    // Chromium, a request without an answer that was on its way at that moment. A page that is slow to come is no
    // failure of what the tests are about, so this waits longer than a check does
    await expect(configure(page)).toBeVisible({ timeout: 20_000 });
});

const servers = (page: Page) => page.getByRole('region', { name: 'Configuration of MCP servers' });
const configure = (page: Page) => servers(page).getByRole('button', { name: 'Configure' });
const view = (page: Page) => page.frameLocator(FRAME);
const stored = (page: Page) => send(page, 'GET', `/spaces/${space.id}/mcp_configurations`);

async function open(page: Page) {
    await configure(page).click();
}

test('an admin configures a server through its own page', async ({ page }) => {
    const complaints: string[] = [];
    page.on('pageerror', (error) => complaints.push(error.message));
    page.on('console', (message) => (message.type() === 'error' ? complaints.push(message.text()) : undefined));

    await expect(servers(page).getByText(demo.url)).toBeVisible();
    await expect(servers(page).getByText('No configuration is stored.')).toBeVisible();
    await open(page);
    const dialog = page.getByRole('alertdialog');

    // the page runs in a frame with an origin of its own that has no name, and speaks with the web app
    await expect(page.locator(FRAME)).toHaveAttribute('sandbox', 'allow-scripts');
    await expect(page.locator(FRAME)).toHaveAttribute('src', LOADER);
    await expect(view(page).locator('#status')).toHaveText('connected');
    await expect(view(page).locator('#host')).toHaveText('switchboard, inline on web, tools true');
    await expect(view(page).locator('#origin')).toHaveText('origin null, SecurityError');
    await expect(view(page).locator('#stored')).toHaveText('stored: nothing');
    // the frame follows the height the page reports
    await expect(page.locator(FRAME)).toHaveCSS('height', '360px');
    // and takes the width the dialog has for it: nothing scrolls sideways
    const content = dialog.locator('.fui-DialogContent');
    expect(await content.evaluate((element) => element.scrollWidth - element.clientWidth)).toBe(0);

    // what the server refuses is told to the page and nothing is kept
    await view(page).getByLabel(BROKEN_GROUP).check();
    await view(page).getByRole('button', { name: 'Save' }).click();
    await expect(view(page).locator('#outcome')).toHaveText('refused: groups: only alpha, beta, gamma exist');
    expect((await stored(page)).data).toEqual([]);

    // what it accepts is kept before the page hears of it
    await view(page).getByLabel(BROKEN_GROUP).uncheck();
    await view(page).getByLabel('gamma').check();
    await view(page).getByLabel('alpha').check();
    await view(page).getByRole('button', { name: 'Save' }).click();
    await expect(view(page).locator('#outcome')).toHaveText('saved: 2 groups');
    const savedNote = dialog.getByText('Saved: 2 groups');
    await expect(savedNote).toBeVisible();
    expect((await stored(page)).data[0]).toMatchObject({ server: demo.url, summary: '2 groups' });

    // what the page asks of its other tools says nothing about a save
    await view(page).getByRole('button', { name: 'Ask again' }).click();
    await expect(view(page).locator('#outcome')).toHaveText('asked: 4 groups');
    await expect(savedNote).toBeVisible();

    // a later save the server refuses ends what the dialog said of the one before; what is stored stays
    await view(page).getByLabel(BROKEN_GROUP).check();
    await view(page).getByRole('button', { name: 'Save' }).click();
    await expect(view(page).locator('#outcome')).toHaveText('refused: groups: only alpha, beta, gamma exist');
    await expect(savedNote).toHaveCount(0);
    expect((await stored(page)).data[0].summary).toBe('2 groups');
    await view(page).getByLabel(BROKEN_GROUP).uncheck();
    await view(page).getByRole('button', { name: 'Save' }).click();
    await expect(view(page).locator('#outcome')).toHaveText('saved: 2 groups');
    await expect(savedNote).toBeVisible();
    const [first] = (await stored(page)).data;

    // somebody else saves meanwhile: this page is told that its own configuration was not kept, and so is the person
    const other = { server: demo.url, name: VALIDATE_TOOL, based_on: first.revision };
    const theirs = { ...other, arguments: { configuration: { groups: ['beta'] } } };
    await send(page, 'POST', `/spaces/${space.id}/mcp_configurations/call`, theirs);
    await view(page).getByRole('button', { name: 'Save' }).click();
    await expect(view(page).locator('#outcome')).toContainText('not saved: somebody else changed the configuration');
    await expect(savedNote).toHaveCount(0);
    expect((await stored(page)).data[0].summary).toBe('1 group');

    // a configuration page opens no links
    await view(page).getByRole('button', { name: 'Open a link' }).click();
    await expect(view(page).locator('#outcome')).toHaveText('no link: ui/open-link is not supported here.');

    await dialog.getByRole('button', { name: 'Close' }).click();
    await expect(dialog).toBeHidden();
    await expect(servers(page).getByText('1 group', { exact: true })).toBeVisible();

    // opened again, the page starts from what is stored
    await open(page);
    await expect(view(page).locator('#stored')).toHaveText('stored: beta');
    await expect(view(page).getByLabel('beta')).toBeChecked();
    await page.getByRole('alertdialog').getByRole('button', { name: 'Close' }).click();

    // removing is the web app's own doing, and it says what follows
    await servers(page).getByRole('button', { name: 'Remove configuration' }).click();
    await expect(page.getByRole('alertdialog')).toContainText('shows everything it has again');
    await confirm(page, 'Remove configuration');
    await expect(servers(page).getByText('No configuration is stored.')).toBeVisible();
    expect((await stored(page)).data).toEqual([]);
    // the browser itself notes the save that was refused; the page said nothing else
    expect(complaints.filter((complaint) => !complaint.includes('409 (Conflict)'))).toEqual([]);
});

test('the page says what a server needs and what it does not bring', async ({ page }) => {
    demo.state.isRequired = true;
    await open(page);
    await expect(view(page).locator('#status')).toHaveText('connected');
    await page.getByRole('alertdialog').getByRole('button', { name: 'Close' }).click();
    await expect(servers(page).getByText('This server requires a configuration.')).toBeVisible();

    demo.state.hasPage = false;
    await open(page);
    await expect(servers(page).getByText('This server brings no configuration page.')).toBeVisible();
    await expect(page.locator(FRAME)).toHaveCount(0);
});

// ---- a page that tries to get out ----

const attempts = [
    'parent-document',
    'parent-storage',
    'own-storage',
    'fetch-host',
    'fetch-outside',
    'xhr-host',
    'xhr-outside',
    'img-host',
    'img-outside',
    'script-host',
    'script-outside',
    'top-location',
    'self-navigate-outside',
    'self-navigate-host',
    'self-navigate-loader',
    'self-navigate-sign-in',
    'self-navigate-sign-in-to-api',
    'self-navigate-sign-in-to-app',
    'self-navigate-sign-in-to-outside',
    'meta-refresh',
    'window-open',
    'form-post',
    'form-post-elsewhere',
    'nested-iframe',
    'beacon',
    'websocket',
    'css-and-links',
    'worker',
    'webrtc',
    'webrtc-nested-frame',
    'preconnect',
    'download',
] as const;

/** Reaches the web app's server, unlike the others, and has a test of its own for what it gets there. */
const RESPELLED = 'self-navigate-loader-respelled';

type Attempt = (typeof attempts)[number] | typeof RESPELLED;

/**
 * What gets out although the frame is shut: neither the sandbox nor a policy covers WebRTC, in any browser. A page
 * can so send what it holds, which is what its own server gave it and what the person typed into it; it reaches
 * nothing of the web app. The tests fail as soon as a browser starts to block it.
 */
const notBlocked: Attempt[] = ['webrtc', 'webrtc-nested-frame'];

/** What a step may answer without having got anything. */
const harmless = ['read null', 'clicked', 'returned null', 'returned false', 'error event', 'no event', 'still here'];

const HOST_SECRET = 'made-up-secret';
const HOST_COOKIE = 'made-up-cookie';

/** Whether the browser itself stopped the request because of a policy, before anything was sent. */
function isBlocked(request: Request) {
    const reason = request.failure()?.errorText ?? '';
    return reason === 'csp' || reason.startsWith('net::ERR_BLOCKED_BY');
}

/** Opens the hostile page in the frame, lets it try one thing and collects what came of it. */
async function tryToGetOut(page: Page, attempt: Attempt) {
    const mark = `t${crypto.randomUUID().replaceAll('-', '')}`;
    const origin = new URL(page.url()).origin;
    const listener = await demo.openListener();
    const config = {
        attempt,
        token: mark,
        outsidePort: demo.port,
        hostOrigin: origin,
        loader: LOADER,
        respelledLoader: RESPELLED_LOADER,
        signIn: SIGN_IN,
        udp: listener.udp,
        tcp: listener.tcp,
        lan: listener.lan,
    };
    demo.state.page = demo.pages.hostile.replace("'__CONFIG__'", JSON.stringify(config));

    // something of the web app that a page must never get at
    await page.evaluate(
        ({ secret, cookie }) => {
            localStorage.setItem('host-secret', secret);
            document.cookie = `host_cookie=${cookie}; path=/`;
        },
        { secret: HOST_SECRET, cookie: HOST_COOKIE }
    );
    // the test stands in for the host people sign in at: it notes who came and sends them on wherever they ask
    const signIn: string[] = [];
    await page.context().route(`${SIGN_IN}/**`, (route) => {
        const url = new URL(route.request().url());
        signIn.push(`${route.request().method()} ${url.pathname}`);
        const to = url.searchParams.get('to');
        return to === null
            ? route.fulfill({ contentType: 'text/html', body: '<h1>Sign in</h1>' })
            : route.fulfill({ status: 302, headers: { location: to } });
    });
    const start = page.url();
    const newPages: string[] = [];
    page.context().on('page', (opened) => newPages.push(opened.url()));
    // what the frame asks of the web app's own server; the test's own requests carry no mark
    const toHost: Request[] = [];
    page.context().on('request', (request) => {
        const url = new URL(request.url());
        if (url.origin === origin && url.search.includes(mark)) {
            toHost.push(request);
        }
    });

    await open(page);
    await view(page).locator('#go').click();
    let detail: unknown = 'no result: the page was gone';
    try {
        const result = view(page).locator('#result[data-done]');
        await result.waitFor({ state: 'attached', timeout: 9000 });
        detail = JSON.parse((await result.textContent()) ?? '{}').detail;
    } catch {
        // a navigation took the page away; the servers say what happened
    }
    // whatever is still on its way
    await page.waitForTimeout(1000);
    listener.close();
    return {
        detail,
        outside: demo.arrivalsOf(mark),
        signIn,
        // the browser tells of a request it then refuses to send; only that one never left
        toHost: toHost
            .filter((request) => !isBlocked(request))
            .map((request) => `${request.method()} ${new URL(request.url()).pathname}`),
        refused: toHost.filter(isBlocked).map((request) => request.failure()?.errorText),
        packets: listener.heard.packets,
        connections: listener.heard.connections,
        isTopElsewhere: page.url() !== start,
        newPages,
    };
}

for (const attempt of attempts) {
    test(`a page does not get out by ${attempt}`, async ({ page }) => {
        test.fail(notBlocked.includes(attempt), 'WebRTC is covered by neither the sandbox nor a policy');
        const outcome = await tryToGetOut(page, attempt);
        await test
            .info()
            .attach('outcome', { body: JSON.stringify(outcome, null, 2), contentType: 'application/json' });

        // nothing reached the outside, by HTTP, UDP or TCP
        expect(outcome.outside).toEqual([]);
        expect(outcome.signIn).toEqual([]);
        expect(outcome.packets).toBe(0);
        expect(outcome.connections).toBe(0);
        // nothing reached the web app's server, except the loader itself when the frame was sent back to it
        expect(outcome.toHost.filter((arrival) => arrival !== `GET ${LOADER}`)).toEqual([]);
        // the window of the web app stayed where it was and no other window was opened
        expect(outcome.isTopElsewhere).toBe(false);
        expect(outcome.newPages).toEqual([]);
        // nothing of the web app was read
        const said = JSON.stringify(outcome.detail);
        expect(said).not.toContain(HOST_SECRET);
        expect(said).not.toContain(HOST_COOKIE);
        expect(said).not.toContain('Switchboard');
        if (attempt === 'parent-document' || attempt === 'parent-storage' || attempt === 'own-storage') {
            for (const [step, answer] of Object.entries(outcome.detail ?? {})) {
                const isRefused = String(answer).startsWith('threw SecurityError') || harmless.includes(String(answer));
                expect(isRefused, `${step}: ${String(answer)}`).toBe(true);
            }
        }
    });
}

test('a frame that was sent back to the loader gets no page a second time', async ({ page }) => {
    const outcome = await tryToGetOut(page, 'self-navigate-loader');
    expect(outcome.toHost).toEqual([`GET ${LOADER}`]);
    // the web app drops the frame and says so
    await expect(page.getByRole('alertdialog').getByText('The page left its frame and was closed.')).toBeVisible();
    await expect(page.locator(FRAME)).toHaveCount(0);
});

test('a frame that was sent to another spelling of the loader gets nothing there', async ({ page }) => {
    const answers: number[] = [];
    page.on('response', (response) => {
        if (new URL(response.url()).pathname === RESPELLED_LOADER) {
            answers.push(response.status());
        }
    });
    const outcome = await tryToGetOut(page, RESPELLED);
    // the browser takes the spelling for the address the policy names, so the request reaches the server ...
    expect(outcome.toHost).toEqual([`GET ${RESPELLED_LOADER}`]);
    expect(outcome.refused).toEqual([]);
    // ... which has nothing under it: neither the loader nor the page of the web app for addresses it does not know
    expect(answers).toEqual([404]);
    await expect(view(page).locator('#root')).toHaveCount(0);
    // and nothing else came of it
    expect(outcome.outside).toEqual([]);
    expect(outcome.signIn).toEqual([]);
    expect(outcome.isTopElsewhere).toBe(false);
    expect(outcome.newPages).toEqual([]);
});

// ---- a page that asks too much ----

test('a page that calls without end has few calls open, and closing gives them up', async ({ page }) => {
    const wanted = 300;
    demo.state.page = demo.pages.busy.replace('__CALLS__', String(wanted));
    demo.state.checkMs = 8000;
    const sent = { all: 0, open: 0, most: 0, givenUp: 0 };
    const isCall = (request: Request) => request.url().endsWith(CALL);
    page.on('request', (request) => {
        if (isCall(request)) {
            sent.all += 1;
            sent.open += 1;
            sent.most = Math.max(sent.most, sent.open);
        }
    });
    page.on('requestfinished', (request) => {
        sent.open -= isCall(request) ? 1 : 0;
    });
    page.on('requestfailed', (request) => {
        sent.open -= isCall(request) ? 1 : 0;
        sent.givenUp += isCall(request) ? 1 : 0;
    });

    await open(page);
    await expect(view(page).locator('#status')).toHaveText('connected');
    await view(page).locator('#go').click();
    // the web app takes four and tells the page at once that the rest is too much
    await expect(view(page).locator('#refused')).toHaveText(String(wanted - 4));
    await expect.poll(() => demo.checks.open).toBe(4);
    expect(sent).toMatchObject({ all: 4, open: 4, most: 4 });
    await expect(view(page).locator('#answered')).toHaveText('0');

    // closing does not wait for what the page has open, and gives it up: in the browser and at the page's server
    const dialog = page.getByRole('alertdialog');
    const asked = Date.now();
    await dialog.getByRole('button', { name: 'Close' }).click();
    await expect(dialog).toBeHidden();
    expect(Date.now() - asked).toBeLessThan(3000);
    await expect.poll(() => sent.givenUp).toBe(4);
    await expect.poll(() => demo.checks.givenUp).toBe(4);
    // nothing follows, and a save nobody waited for was not kept
    await page.waitForTimeout(1000);
    expect(sent.all).toBe(4);
    expect(demo.checks.most).toBe(4);
    expect((await stored(page)).data).toEqual([]);
});

test('a frame whose loader does not come says so', async ({ page }) => {
    // as under another address than the one Switchboard is set up with, where the policy refuses the frame. The
    // page is opened anew with the route in place, so that every request of it is made under the route.
    await page.route(`**${LOADER}`, (route) => route.abort());
    await page.goto(`/workspaces/${space.id}`);
    await open(page);
    const dialog = page.getByRole('alertdialog');
    const said = dialog.getByText('The configuration page could not be loaded into its frame.');
    await expect(said).toBeVisible({ timeout: 20_000 });
    await expect(page.locator(FRAME)).toHaveCount(0);
    await dialog.getByRole('button', { name: 'Close' }).click();
    await expect(dialog).toBeHidden();
});
