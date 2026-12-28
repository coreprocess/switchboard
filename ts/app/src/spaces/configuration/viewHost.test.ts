import { expect, test, vi } from 'vitest';
import { createViewHost, type ViewHostOptions } from './viewHost.ts';

type Posted = {
    id?: string | number;
    method?: string;
    params?: unknown;
    result?: unknown;
    error?: { code: number; message: string };
};

function isPosted(message: unknown): message is Posted {
    return typeof message === 'object' && message !== null;
}

/** A host with a page that records what it is sent. */
function stage(options: Partial<ViewHostOptions> = {}) {
    const posted: Posted[] = [];
    const heights: number[] = [];
    let left = 0;
    let silent = 0;
    const host = createViewHost({
        post: (message) => {
            if (isPosted(message)) {
                posted.push(message);
            }
        },
        html: '<p>page</p>',
        toolInput: { configuration: null },
        toolResult: { content: [], structuredContent: { groups: ['alpha'] } },
        theme: 'dark',
        locale: 'en-GB',
        callTool: async (name) => ({ content: [{ type: 'text', text: name }] }),
        onHeight: (height) => heights.push(height),
        onLeft: () => {
            left += 1;
        },
        onSilent: () => {
            silent += 1;
        },
        ...options,
    });
    const request = (id: number, method: string, params?: unknown) =>
        host.receive({ jsonrpc: '2.0', id, method, params });
    const notify = (method: string, params?: unknown) => host.receive({ jsonrpc: '2.0', method, params });
    /** The page as far as a well-behaved one gets before it shows anything. */
    const open = () => {
        notify('ui/notifications/sandbox-proxy-ready');
        request(1, 'ui/initialize', { protocolVersion: '2026-01-26' });
        notify('ui/notifications/initialized');
    };
    const answerTo = (id: number) => posted.find((message) => message.id === id);
    return { host, posted, heights, request, notify, open, answerTo, timesLeft: () => left, timesSilent: () => silent };
}

/** Lets the promises of a tool call run out. */
const settled = () => new Promise((resolve) => setTimeout(resolve, 0));

/** A tool whose calls end when the test says so. */
function slowTool() {
    const open: { name: string; signal: AbortSignal; end: (result: unknown) => void; fail: (error: Error) => void }[] =
        [];
    const callTool = (name: string, _input: Record<string, unknown>, signal: AbortSignal) =>
        new Promise<unknown>((end, fail) => {
            open.push({ name, signal, end, fail });
        });
    return { open, callTool };
}

test('the page is handed over once and gets its input only after it said that it is ready', () => {
    const { posted, request, notify, answerTo } = stage();
    // nothing is said to a frame that has not asked for its page
    request(1, 'ui/initialize', { protocolVersion: '2026-01-26' });
    expect(posted).toEqual([]);

    notify('ui/notifications/sandbox-proxy-ready');
    expect(posted).toEqual([
        { jsonrpc: '2.0', method: 'ui/notifications/sandbox-resource-ready', params: { html: '<p>page</p>' } },
    ]);
    request(2, 'ui/initialize', { protocolVersion: '2026-01-26' });
    expect(answerTo(2)?.result).toEqual({
        protocolVersion: '2026-01-26',
        hostInfo: { name: 'switchboard', version: '1' },
        hostCapabilities: { serverTools: {} },
        hostContext: { theme: 'dark', locale: 'en-GB', displayMode: 'inline', platform: 'web' },
    });
    expect(posted).toHaveLength(2);

    notify('ui/notifications/initialized');
    notify('ui/notifications/initialized');
    expect(posted.slice(2)).toEqual([
        { jsonrpc: '2.0', method: 'ui/notifications/tool-input', params: { arguments: { configuration: null } } },
        {
            jsonrpc: '2.0',
            method: 'ui/notifications/tool-result',
            params: { content: [], structuredContent: { groups: ['alpha'] } },
        },
    ]);
});

test('a version nobody knows is answered with the one this host prefers', () => {
    const { request, notify, answerTo } = stage();
    notify('ui/notifications/sandbox-proxy-ready');
    request(1, 'ui/initialize', { protocolVersion: '1999-01-01' });
    request(2, 'ui/initialize');
    expect(answerTo(1)?.result).toMatchObject({ protocolVersion: '2026-01-26' });
    expect(answerTo(2)?.result).toMatchObject({ protocolVersion: '2026-01-26' });
});

test('tools are called for the page with nothing but their name and input', async () => {
    const callTool = vi.fn(async (name: string, input: Record<string, unknown>, _signal: AbortSignal) => ({
        called: name,
        input,
    }));
    const { open, request, answerTo } = stage({ callTool });
    request(5, 'tools/call', { name: 'check', arguments: {} });
    expect(callTool).not.toHaveBeenCalled();
    open();
    request(6, 'tools/call', { name: 'check', arguments: { configuration: { a: 1 } }, _meta: { progressToken: 3 } });
    request(7, 'tools/call', { name: 'check', arguments: 'everything' });
    request(8, 'ping');
    await settled();
    expect(callTool.mock.calls).toEqual([['check', { configuration: { a: 1 } }, expect.any(AbortSignal)]]);
    expect(callTool.mock.calls[0]?.[2].aborted).toBe(false);
    expect(answerTo(6)?.result).toEqual({ called: 'check', input: { configuration: { a: 1 } } });
    expect(answerTo(7)?.error?.code).toBe(-32602);
    expect(answerTo(8)?.result).toEqual({});
});

test('a call that fails is answered with an error that says why', async () => {
    const callTool = async () => {
        throw new Error('somebody else changed the configuration of this server meanwhile');
    };
    const { open, request, answerTo } = stage({ callTool });
    open();
    request(2, 'tools/call', { name: 'check', arguments: {} });
    await settled();
    expect(answerTo(2)?.error).toEqual({
        code: -32000,
        message: 'somebody else changed the configuration of this server meanwhile',
    });
    expect(answerTo(2)?.result).toBeUndefined();
});

test('everything a configuration page has no use for is refused', () => {
    const { open, request, notify, answerTo, posted } = stage();
    request(2, 'tools/call', { name: 'check' });
    open();
    const refused = ['ui/open-link', 'ui/message', 'ui/update-model-context', 'ui/request-display-mode', 'tools/list'];
    refused.forEach((method, index) => {
        request(10 + index, method, { url: 'https://example.com' });
        expect(answerTo(10 + index)?.error, method).toEqual({
            code: -32601,
            message: `${method} is not supported here.`,
        });
    });
    const before = posted.length;
    notify('notifications/message', { level: 'info', data: 'hello' });
    notify('ui/notifications/unknown');
    expect(posted).toHaveLength(before);
});

test('a request before the page is initialized is refused', () => {
    const { request, notify, answerTo } = stage();
    notify('ui/notifications/sandbox-proxy-ready');
    request(3, 'tools/call', { name: 'check' });
    expect(answerTo(3)?.error?.code).toBe(-32600);
});

test('the frame follows the height the page reports', () => {
    const { open, notify, heights } = stage();
    open();
    notify('ui/notifications/size-changed', { width: 600, height: 480 });
    notify('ui/notifications/size-changed', { height: 'tall' });
    notify('ui/notifications/size-changed');
    expect(heights).toEqual([480]);
});

test('a frame that comes back to the loader gets nothing any more', async () => {
    const callTool = vi.fn(async () => ({}));
    const { open, request, notify, posted, timesLeft, host } = stage({ callTool });
    open();
    const before = posted.length;
    notify('ui/notifications/sandbox-proxy-ready');
    expect(timesLeft()).toBe(1);
    // neither the page again nor an answer to whatever is in the frame now
    notify('ui/notifications/sandbox-proxy-ready');
    request(2, 'ui/initialize', { protocolVersion: '2026-01-26' });
    request(3, 'tools/call', { name: 'check', arguments: {} });
    await host.teardown();
    await settled();
    expect(posted).toHaveLength(before);
    expect(callTool).not.toHaveBeenCalled();
    expect(timesLeft()).toBe(1);
});

test('the page is told before its frame closes, and a page that says nothing holds nobody up', async () => {
    const unopened = stage();
    await unopened.host.teardown();
    expect(unopened.posted).toEqual([]);

    const { open, host, posted } = stage();
    open();
    const closing = host.teardown();
    const asked = posted.at(-1);
    expect(asked).toMatchObject({ method: 'ui/resource-teardown', params: {} });
    // whoever asks again waits for the same end; the page is told once
    expect(host.teardown()).toBe(closing);
    expect(posted.filter((message) => message.method === 'ui/resource-teardown')).toHaveLength(1);
    host.receive({ jsonrpc: '2.0', id: asked?.id, result: {} });
    await closing;

    vi.useFakeTimers();
    const quiet = stage();
    quiet.open();
    let isOver = false;
    const silent = quiet.host.teardown().then(() => {
        isOver = true;
    });
    await vi.advanceTimersByTimeAsync(499);
    expect(isOver).toBe(false);
    await vi.advanceTimersByTimeAsync(1);
    await silent;
    expect(isOver).toBe(true);
    vi.useRealTimers();
});

test('a page has only a few calls running at once, and the rest is refused at once', async () => {
    const { open: running, callTool } = slowTool();
    const { open, request, answerTo, posted } = stage({ callTool });
    open();
    const before = posted.length;
    for (let id = 100; id < 150; id++) {
        request(id, 'tools/call', { name: `check-${id}`, arguments: {} });
    }
    await settled();
    expect(running.map((call) => call.name)).toEqual(['check-100', 'check-101', 'check-102', 'check-103']);
    // every other call got its answer without waiting for anything
    expect(posted).toHaveLength(before + 46);
    for (let id = 104; id < 150; id++) {
        expect(answerTo(id)?.error, String(id)).toEqual({
            code: -32000,
            message: 'Too many calls at once; wait for one to end.',
        });
    }

    // a call that ended, well or not, makes room for another
    running[0]?.end({ content: [] });
    running[1]?.fail(new Error('the server did not do it'));
    await settled();
    expect(answerTo(100)?.result).toEqual({ content: [] });
    expect(answerTo(101)?.error?.message).toBe('the server did not do it');
    request(200, 'tools/call', { name: 'check-200', arguments: {} });
    request(201, 'tools/call', { name: 'check-201', arguments: {} });
    request(202, 'tools/call', { name: 'check-202', arguments: {} });
    await settled();
    expect(running.map((call) => call.name).slice(4)).toEqual(['check-200', 'check-201']);
    expect(answerTo(202)?.error?.code).toBe(-32000);
    expect(running.every((call) => !call.signal.aborted)).toBe(true);
});

test('a frame that closes gives up what its page has running and takes nothing more', async () => {
    const { open: running, callTool } = slowTool();
    const { open, request, notify, host, posted, heights } = stage({ callTool });
    open();
    request(2, 'tools/call', { name: 'check', arguments: {} });
    request(3, 'tools/call', { name: 'check', arguments: {} });
    await settled();
    expect(running).toHaveLength(2);

    const closing = host.teardown();
    expect(running.every((call) => call.signal.aborted)).toBe(true);
    const asked = posted.at(-1);
    expect(asked).toMatchObject({ method: 'ui/resource-teardown' });
    const told = posted.length;

    // what comes late is said to nobody, and so is what a call that was given up throws
    running[0]?.end({ content: [] });
    running[1]?.fail(new DOMException('The operation was aborted.', 'AbortError'));
    // the page gets nothing done any more
    request(4, 'tools/call', { name: 'check', arguments: {} });
    request(5, 'ping');
    request(6, 'ui/initialize', { protocolVersion: '2026-01-26' });
    notify('ui/notifications/size-changed', { height: 480 });
    await settled();
    expect(running).toHaveLength(2);
    expect(heights).toEqual([]);
    expect(posted).toHaveLength(told);

    host.receive({ jsonrpc: '2.0', id: asked?.id, result: {} });
    await closing;
    expect(posted).toHaveLength(told);
});

test('a frame that is gone is closed without a word to its page', async () => {
    const { open: running, callTool } = slowTool();
    const { open, request, host, posted, timesLeft } = stage({ callTool });
    open();
    request(2, 'tools/call', { name: 'check', arguments: {} });
    await settled();
    const before = posted.length;
    host.close();
    expect(running[0]?.signal.aborted).toBe(true);
    running[0]?.end({ content: [] });
    request(3, 'tools/call', { name: 'check', arguments: {} });
    await host.teardown();
    await settled();
    expect(posted).toHaveLength(before);
    expect(running).toHaveLength(1);
    expect(timesLeft()).toBe(0);
});

test('a frame that comes back to the loader loses the calls of its page', async () => {
    const { open: running, callTool } = slowTool();
    const { open, request, notify, posted } = stage({ callTool });
    open();
    request(2, 'tools/call', { name: 'check', arguments: {} });
    await settled();
    const before = posted.length;
    notify('ui/notifications/sandbox-proxy-ready');
    expect(running[0]?.signal.aborted).toBe(true);
    running[0]?.end({ content: [] });
    await settled();
    expect(posted).toHaveLength(before);
});

test('a loader that does not report in time is given up', async () => {
    vi.useFakeTimers();
    const { notify, posted, timesSilent } = stage();
    await vi.advanceTimersByTimeAsync(9_999);
    expect(timesSilent()).toBe(0);
    await vi.advanceTimersByTimeAsync(1);
    expect(timesSilent()).toBe(1);
    // whatever reports now gets no page
    notify('ui/notifications/sandbox-proxy-ready');
    expect(posted).toEqual([]);

    const inTime = stage();
    await vi.advanceTimersByTimeAsync(9_000);
    inTime.notify('ui/notifications/sandbox-proxy-ready');
    await vi.advanceTimersByTimeAsync(60_000);
    expect(inTime.timesSilent()).toBe(0);
    expect(inTime.posted).toHaveLength(1);

    const closed = stage();
    closed.host.close();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(closed.timesSilent()).toBe(0);
    vi.useRealTimers();
});
