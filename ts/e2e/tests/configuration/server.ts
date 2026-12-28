// An MCP server that brings a configuration page (`spec/mcp-configuration.md`), played by the test. A configuration
// names groups. The server keeps nothing between requests, and it records every request that is none of MCP: that is
// what a page got out of its frame.

import { createSocket } from 'node:dgram';
import { readFile } from 'node:fs/promises';
import { createServer, type IncomingMessage } from 'node:http';
import { type AddressInfo, createServer as createTcpServer } from 'node:net';
import { networkInterfaces } from 'node:os';

const EXTENSION = 'io.github.coreprocess/configuration';
const PAGE_URI = 'ui://demo/configuration';
const OPTIONS_TOOL = 'get_configuration_options';
export const VALIDATE_TOOL = 'validate_configuration';
export const GROUPS = ['alpha', 'beta', 'gamma'];
/** A group that can be chosen but that the server does not accept. */
export const BROKEN_GROUP = 'delta';
const INVALID_PARAMS = -32602;
const OPEN = { 'access-control-allow-origin': '*', 'cache-control': 'no-store' };

type Fields = Record<string, unknown>;
type Answer = { result: unknown } | { error: { code: number; message: string; data?: Fields } };

const isFields = (value: unknown): value is Fields =>
    typeof value === 'object' && value !== null && !Array.isArray(value);

const fileText = (name: string) => readFile(new URL(name, import.meta.url), 'utf8');

function refusal(message: string, marker?: string): Answer {
    const data = marker === undefined ? undefined : { [EXTENSION]: marker };
    return { error: { code: INVALID_PARAMS, message, data } };
}

function text(said: string, structuredContent?: Fields, isError = false): Answer {
    return { result: { content: [{ type: 'text', text: said }], structuredContent, isError } };
}

function tool(name: string, description: string, ui?: Fields) {
    const inputSchema = { type: 'object', properties: {} };
    return { name, description, inputSchema, _meta: ui === undefined ? undefined : { ui } };
}

/** The groups a configuration names; nothing when it is not one of this server. */
function groupsOf(configuration: unknown): string[] | undefined {
    if (!isFields(configuration) || !Array.isArray(configuration.groups)) {
        return undefined;
    }
    const groups = configuration.groups.filter((group) => typeof group === 'string' && GROUPS.includes(group));
    return groups.length === configuration.groups.length ? groups : undefined;
}

/** What the server says and serves; a test changes it between two steps. */
type State = {
    page: string;
    isRequired: boolean;
    hasPage: boolean;
    /** How long the server takes to check a configuration. */
    checkMs: number;
};

function configuring(method: string, params: Fields, state: State): Answer {
    const input = isFields(params.arguments) ? params.arguments : {};
    if (method === 'tools/list') {
        const tools = [
            tool(OPTIONS_TOOL, 'Tells what can be configured', { visibility: ['app'], resourceUri: PAGE_URI }),
            tool(VALIDATE_TOOL, 'Checks a configuration', { visibility: ['app'] }),
        ];
        return { result: { tools } };
    }
    if (method === 'resources/read' && params.uri === PAGE_URI) {
        const page = { uri: PAGE_URI, mimeType: 'text/html;profile=mcp-app', text: state.page };
        return { result: { contents: [page] } };
    }
    if (method === 'tools/call' && params.name === OPTIONS_TOOL) {
        return text('Some groups can be chosen.', { groups: [...GROUPS, BROKEN_GROUP] });
    }
    if (method === 'tools/call' && params.name === VALIDATE_TOOL) {
        const groups = groupsOf(input.configuration);
        if (groups === undefined) {
            return text(`groups: only ${GROUPS.join(', ')} exist`, undefined, true);
        }
        const summary = groups.length === 1 ? '1 group' : `${groups.length} groups`;
        return text(summary, { configuration: { groups: groups.toSorted() }, summary });
    }
    return refusal('not offered while somebody configures');
}

function respond(message: Fields, state: State): Answer {
    const { method } = message;
    const params = isFields(message.params) ? message.params : {};
    if (method === 'initialize') {
        const declared = { options: OPTIONS_TOOL, validate: VALIDATE_TOOL, required: state.isRequired };
        const extensions = state.hasPage ? { [EXTENSION]: declared } : {};
        const serverInfo = { name: 'demo', version: '1' };
        return { result: { protocolVersion: '2025-11-25', capabilities: { tools: {}, extensions }, serverInfo } };
    }
    const field = isFields(params._meta) ? params._meta[EXTENSION] : undefined;
    if (isFields(field) && field.configuring === true && typeof method === 'string') {
        return configuring(method, params, state);
    }
    const groups = isFields(field) ? groupsOf(field.value) : undefined;
    if (field !== undefined && groups === undefined) {
        return refusal('the configuration cannot be read', 'invalid');
    }
    if (method === 'tools/list') {
        const all = state.isRequired ? [] : ['everything'];
        return { result: { tools: (groups ?? all).map((group) => tool(group, `The sources of ${group}`)) } };
    }
    return refusal('not offered');
}

async function bodyOf(request: IncomingMessage): Promise<string> {
    const chunks: Buffer[] = [];
    for await (const chunk of request) {
        chunks.push(Buffer.from(chunk));
    }
    return Buffer.concat(chunks).toString('utf8');
}

function lanAddress(): string | undefined {
    const addresses = Object.values(networkInterfaces()).flatMap((list) => list ?? []);
    return addresses.find(({ family, internal }) => family === 'IPv4' && !internal)?.address;
}

/** Ports that count what reaches them without HTTP: packets and connections of WebRTC or a preconnect. */
async function openListener() {
    const heard = { packets: 0, connections: 0 };
    const udp = createSocket('udp4');
    udp.on('message', () => {
        heard.packets += 1;
    });
    await new Promise<void>((resolve) => udp.bind(0, '0.0.0.0', resolve));
    const tcp = createTcpServer((socket) => {
        heard.connections += 1;
        socket.on('error', () => undefined);
    });
    await new Promise<void>((resolve) => tcp.listen(0, '0.0.0.0', resolve));
    const tcpAddress = tcp.address();
    return {
        udp: udp.address().port,
        tcp: isAddress(tcpAddress) ? tcpAddress.port : 0,
        lan: lanAddress(),
        heard,
        close: () => {
            udp.close();
            tcp.close();
        },
    };
}

function isAddress(address: AddressInfo | string | null): address is AddressInfo {
    return typeof address === 'object' && address !== null;
}

export async function startDemoServer() {
    const state: State = { page: await fileText('page.html'), isRequired: false, hasPage: true, checkMs: 0 };
    const pages = { demo: state.page, hostile: await fileText('hostile.html'), busy: await fileText('busy.html') };
    const arrivals: string[] = [];
    /** How many checks were open at the server at once at most, and how often it was told that nobody waits. */
    const checks = { open: 0, most: 0, givenUp: 0 };
    /** The configurations that came with requests for agents, in the order they came. */
    const applied: unknown[] = [];

    const server = createServer(async (request, response) => {
        const path = (request.url ?? '/').split('?')[0];
        const body = await bodyOf(request);
        if (path !== '/mcp' || request.method !== 'POST') {
            arrivals.push(`${request.method} ${request.url}`);
            response.writeHead(200, { 'content-type': 'text/plain', ...OPEN }).end('leaked');
            return;
        }
        const message: unknown = JSON.parse(body);
        if (!isFields(message) || message.id === undefined) {
            if (isFields(message) && message.method === 'notifications/cancelled') {
                checks.givenUp += 1;
            }
            response.writeHead(202).end();
            return;
        }
        const meta = isFields(message.params) ? message.params._meta : undefined;
        const field = isFields(meta) ? meta[EXTENSION] : undefined;
        if (isFields(field) && 'value' in field) {
            applied.push(field.value);
        }
        const answer = { jsonrpc: '2.0', id: message.id, ...respond(message, state) };
        if (isFields(message.params) && message.params.name === VALIDATE_TOOL) {
            checks.open += 1;
            checks.most = Math.max(checks.most, checks.open);
            await new Promise((resolve) => setTimeout(resolve, state.checkMs));
            checks.open -= 1;
        }
        response.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify(answer));
    });
    server.on('upgrade', (request, socket) => {
        arrivals.push(`UPGRADE ${request.url}`);
        socket.end('HTTP/1.1 400 Bad Request\r\n\r\n');
    });
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
    const address = server.address();
    const port = isAddress(address) ? address.port : 0;

    return {
        /** The address of its MCP endpoint. */
        url: `http://127.0.0.1:${port}/mcp`,
        port,
        state,
        pages,
        applied,
        checks,
        /** Whatever reached the server from a page that carried the mark, without its query. */
        arrivalsOf: (mark: string) =>
            arrivals.filter((arrival) => arrival.includes(mark)).map((arrival) => arrival.split('?')[0] ?? arrival),
        openListener,
        close: () => new Promise((resolve) => server.close(resolve)),
    };
}

export type DemoServer = Awaited<ReturnType<typeof startDemoServer>>;
