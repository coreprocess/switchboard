// The client of the HTTP API. Every request carries the access token; every failure is thrown as an `ApiError`.

import createClient, { type Client } from 'openapi-fetch';
import { toApiError, UnreachableError } from './error.ts';
import type { paths } from './schema.gen.ts';

export type ClientOptions = {
    /** The token for the next request; nothing where nobody signs in. Throws `SignInEndedError` without a sign-in. */
    accessToken: () => Promise<string | undefined>;
};

export type SwitchboardApi = Client<paths>;

async function authorise(headers: Headers, { accessToken }: ClientOptions) {
    const token = await accessToken();
    if (token !== undefined) {
        headers.set('Authorization', `Bearer ${token}`);
    }
}

/** `fetch`, which tells a lost network with a `TypeError`, as every mistake in the code does. */
async function send(...request: Parameters<typeof fetch>): Promise<Response> {
    try {
        return await fetch(...request);
    } catch (error) {
        throw error instanceof TypeError ? new UnreachableError(error) : error;
    }
}

export function createSwitchboardApi(options: ClientOptions): SwitchboardApi {
    const api = createClient<paths>({ fetch: send });
    api.use({
        async onRequest({ request }) {
            await authorise(request.headers, options);
            return request;
        },
    });
    return api;
}

type Reply<T> = { data?: T; error?: unknown; response: Response };

/** The schema says what a successful answer holds; an empty one has `undefined` as its data. */
function isSuccess<T>(reply: Reply<T>): reply is Reply<T> & { data: T } {
    return reply.response.ok;
}

/** The body of a successful answer. */
export async function answer<T>(reply: Promise<Reply<T>>): Promise<T> {
    const answered = await reply;
    if (!isSuccess(answered)) {
        throw toApiError(answered.response.status, answered.error);
    }
    return answered.data;
}

/** `fetch` for a stream, whose answer is read bit by bit. */
export async function fetchStream(options: ClientOptions, path: string, init: RequestInit = {}): Promise<Response> {
    const headers = new Headers(init.headers);
    await authorise(headers, options);
    const response = await send(path, { ...init, headers });
    if (!response.ok) {
        const body: unknown = await response.json().catch(() => undefined);
        throw toApiError(response.status, body);
    }
    return response;
}
