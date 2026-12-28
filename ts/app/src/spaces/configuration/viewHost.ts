// The web app as the host of one configuration page (`spec/mcp-configuration.md`): MCP Apps over `postMessage`, as
// little of it as configuring needs. It knows no window: whoever owns the frame hands it the frame's messages and
// a way to post into the frame.

import { readHeight, readProtocolVersion, readToolCall, readViewMessage, type ViewMessage } from './viewMessages.ts';

/** The versions of MCP Apps this host speaks, the preferred one first. */
const PROTOCOL_VERSIONS = ['2026-01-26', '2025-11-21'];
const [LATEST_VERSION = ''] = PROTOCOL_VERSIONS;
/** How long a page gets to finish before its frame is closed. */
const TEARDOWN_MS = 500;
/** How long the loader gets to report in; it is one small document of the web app's own server. */
const LOADER_MS = 10_000;
/** How many tools a page has running at once. Each call opens a session with the MCP server. */
const MAX_OPEN_CALLS = 4;

/** The one request this host makes of a page. */
const TEARDOWN_ID = 'host-teardown';

const READY = 'ui/notifications/sandbox-proxy-ready';
const RESOURCE = 'ui/notifications/sandbox-resource-ready';

const INVALID_REQUEST = -32600;
const METHOD_NOT_FOUND = -32601;
const INVALID_PARAMS = -32602;
/** The web app or the server could not do what the page asked for; the message says why. */
const FAILED = -32000;

export type ViewHostOptions = {
    /** Posts a message into the frame. */
    post: (message: unknown) => void;
    /** The page: one HTML document, handed to the loader once. */
    html: string;
    /** What the server's tool was called with and what it answered; the page reads both. */
    toolInput: unknown;
    toolResult: unknown;
    theme: 'light' | 'dark';
    locale: string;
    /**
     * Calls a tool of the server for the page. What it throws is told to the page. The signal ends when nobody waits
     * for the answer any more.
     */
    callTool: (name: string, input: Record<string, unknown>, signal: AbortSignal) => Promise<unknown>;
    onHeight: (height: number) => void;
    /** The frame is back at the loader: the page has left, and nothing is handed to the frame again. */
    onLeft: () => void;
    /** The loader did not report in time: the frame shows nothing, and nothing is handed to it any more. */
    onSilent: () => void;
};

export type ViewHost = {
    /** Takes a message that came from the frame's window. */
    receive: (data: unknown) => void;
    /**
     * Tells the page that its frame closes and waits a moment for it. From its start on nothing is taken from the
     * page any more and its open calls are given up. Asked again, it waits for the same end.
     */
    teardown: () => Promise<void>;
    /** The same without a word to the page, for a frame that is gone already. */
    close: () => void;
};

function messageOf(error: unknown): string {
    return error instanceof Error ? error.message : String(error);
}

export function createViewHost(options: ViewHostOptions): ViewHost {
    const { post } = options;
    let isHandedOver = false;
    let isInitialized = false;
    /** Nothing is taken from the page and nothing is told to it any more. */
    let isClosed = false;
    let openCalls = 0;
    let onTeardownAnswer: (() => void) | undefined;
    let ending: Promise<void> | undefined;
    /** Ends with the host, for every call of the page. */
    const calls = new AbortController();

    /** Says something to the page as long as somebody is listened to there. */
    const say = (message: unknown) => {
        if (!isClosed) {
            post(message);
        }
    };
    const answer = (id: string | number, result: unknown) => say({ jsonrpc: '2.0', id, result });
    const refuse = (id: string | number, code: number, message: string) =>
        say({ jsonrpc: '2.0', id, error: { code, message } });
    const notify = (method: string, params: unknown) => say({ jsonrpc: '2.0', method, params });

    const silence = setTimeout(() => {
        close();
        options.onSilent();
    }, LOADER_MS);

    function close() {
        isClosed = true;
        clearTimeout(silence);
        calls.abort();
    }

    async function callTool(id: string | number, params: Record<string, unknown>) {
        const call = readToolCall(params);
        if (call === undefined) {
            refuse(id, INVALID_PARAMS, 'tools/call takes the name of a tool and an object of arguments');
            return;
        }
        // a page gets no queue: what it sends beyond this would go on long after it is closed
        if (openCalls >= MAX_OPEN_CALLS) {
            refuse(id, FAILED, 'Too many calls at once; wait for one to end.');
            return;
        }
        openCalls += 1;
        try {
            // a call that was given up ends here, too: nothing of it is said to anybody
            answer(id, await options.callTool(call.name, call.arguments, calls.signal));
        } catch (error) {
            refuse(id, FAILED, messageOf(error));
        } finally {
            openCalls -= 1;
        }
    }

    function onRequest({ id, method, params }: Extract<ViewMessage, { kind: 'request' }>) {
        if (method === 'ui/initialize') {
            const wanted = readProtocolVersion(params);
            answer(id, {
                protocolVersion: wanted !== undefined && PROTOCOL_VERSIONS.includes(wanted) ? wanted : LATEST_VERSION,
                hostInfo: { name: 'switchboard', version: '1' },
                hostCapabilities: { serverTools: {} },
                hostContext: { theme: options.theme, locale: options.locale, displayMode: 'inline', platform: 'web' },
            });
            return;
        }
        if (method === 'ping') {
            answer(id, {});
            return;
        }
        if (!isInitialized) {
            refuse(id, INVALID_REQUEST, 'The page has not said that it is initialized.');
            return;
        }
        if (method === 'tools/call') {
            void callTool(id, params);
            return;
        }
        // links, messages to a conversation, context for a model: a configuration page has none of them
        refuse(id, METHOD_NOT_FOUND, `${method} is not supported here.`);
    }

    function onNotification({ method, params }: Extract<ViewMessage, { kind: 'notification' }>) {
        if (method === 'ui/notifications/initialized' && !isInitialized) {
            isInitialized = true;
            notify('ui/notifications/tool-input', { arguments: options.toolInput });
            notify('ui/notifications/tool-result', options.toolResult);
            return;
        }
        if (method === 'ui/notifications/size-changed') {
            const height = readHeight(params);
            if (height !== undefined) {
                options.onHeight(height);
            }
        }
    }

    function receive(data: unknown) {
        const message = readViewMessage(data);
        if (message === undefined) {
            return;
        }
        if (isClosed) {
            // the only thing still heard is that the page has finished
            if (message.kind === 'answer' && message.id === TEARDOWN_ID) {
                onTeardownAnswer?.();
            }
            return;
        }
        if (message.kind === 'notification' && message.method === READY) {
            if (isHandedOver) {
                // whatever sent the frame back to the loader gets no page and no answers any more
                close();
                options.onLeft();
                return;
            }
            isHandedOver = true;
            clearTimeout(silence);
            notify(RESOURCE, { html: options.html });
            return;
        }
        if (!isHandedOver) {
            return;
        }
        if (message.kind === 'request') {
            onRequest(message);
        } else if (message.kind === 'notification') {
            onNotification(message);
        }
    }

    async function end() {
        // a page that never got that far, has left or is gone already is told nothing
        const isListening = isInitialized && !isClosed;
        close();
        if (!isListening) {
            return;
        }
        const answered = new Promise<void>((resolve) => {
            onTeardownAnswer = resolve;
        });
        let late: ReturnType<typeof setTimeout> | undefined;
        const tooLate = new Promise<void>((resolve) => {
            late = setTimeout(resolve, TEARDOWN_MS);
        });
        post({ jsonrpc: '2.0', id: TEARDOWN_ID, method: 'ui/resource-teardown', params: {} });
        await Promise.race([answered, tooLate]);
        clearTimeout(late);
        onTeardownAnswer = undefined;
    }

    function teardown() {
        ending ??= end();
        return ending;
    }

    return { receive, teardown, close };
}
