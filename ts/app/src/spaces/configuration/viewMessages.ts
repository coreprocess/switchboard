// What a configuration page may send to the web app (MCP Apps over `postMessage`). The page comes from an MCP server
// and is not trusted: whatever does not have the shape described here is dropped or refused.

type Id = string | number;
type Fields = Record<string, unknown>;

export type ViewMessage =
    | { kind: 'request'; id: Id; method: string; params: Fields }
    | { kind: 'notification'; method: string; params: Fields }
    /** The page's answer to a request of the web app. */
    | { kind: 'answer'; id: Id };

/** A longer name is no method anyone knows. */
const MAX_METHOD_CHARS = 100;

function isFields(value: unknown): value is Fields {
    return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function isId(value: unknown): value is Id {
    return typeof value === 'string' || (typeof value === 'number' && Number.isFinite(value));
}

/** A JSON-RPC message of the page; nothing for everything else. */
export function readViewMessage(data: unknown): ViewMessage | undefined {
    if (!isFields(data) || data.jsonrpc !== '2.0') {
        return undefined;
    }
    const { id, method } = data;
    if (method === undefined) {
        return isId(id) && ('result' in data || 'error' in data) ? { kind: 'answer', id } : undefined;
    }
    if (typeof method !== 'string' || method.length > MAX_METHOD_CHARS) {
        return undefined;
    }
    const params = data.params ?? {};
    if (!isFields(params)) {
        return undefined;
    }
    if (id === undefined) {
        return { kind: 'notification', method, params };
    }
    return isId(id) ? { kind: 'request', id, method, params } : undefined;
}

/** The tool and its input out of `tools/call`. Everything else the page puts there, such as `_meta`, is left out. */
export function readToolCall(params: Fields): { name: string; arguments: Fields } | undefined {
    const { name } = params;
    const input = params.arguments ?? {};
    if (typeof name !== 'string' || name === '' || !isFields(input)) {
        return undefined;
    }
    return { name, arguments: input };
}

/** The height out of `ui/notifications/size-changed`. */
export function readHeight(params: Fields): number | undefined {
    const { height } = params;
    return typeof height === 'number' && Number.isFinite(height) && height >= 0 ? height : undefined;
}

/** The version of MCP Apps the page asks for in `ui/initialize`. */
export function readProtocolVersion(params: Fields): string | undefined {
    return typeof params.protocolVersion === 'string' ? params.protocolVersion : undefined;
}
