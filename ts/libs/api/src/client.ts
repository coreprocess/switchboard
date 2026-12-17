// The client of the HTTP API. Every request carries the access token; every failure is thrown as an `ApiError`.

import createClient, { type Client } from 'openapi-fetch';
import { toApiError } from './error.ts';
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

export function createSwitchboardApi(options: ClientOptions): SwitchboardApi {
    const api = createClient<paths>();
    api.use({
        async onRequest({ request }) {
            await authorise(request.headers, options);
            return request;
        },
    });
    return api;
}

type Reply<T> = { data?: T; error?: unknown; response: Response };

/** The body of a successful answer. */
export async function answer<T>(reply: Promise<Reply<T>>): Promise<T> {
    const { data, error, response } = await reply;
    if (!response.ok) {
        throw toApiError(response.status, error);
    }
    return data as T;
}

/** `fetch` for what is not JSON: files and streams. */
export async function fetchRaw(options: ClientOptions, path: string, init: RequestInit = {}): Promise<Response> {
    const headers = new Headers(init.headers);
    await authorise(headers, options);
    const response = await fetch(path, { ...init, headers });
    if (!response.ok) {
        const body: unknown = await response.json().catch(() => undefined);
        throw toApiError(response.status, body);
    }
    return response;
}
