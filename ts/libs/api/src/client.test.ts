import { afterEach, expect, test, vi } from 'vitest';
import { answer, createSwitchboardApi, fetchStream } from './client.ts';
import { isFinalError, UnreachableError } from './error.ts';

const options = { accessToken: async () => undefined };
// Node's requests need a whole address
const baseUrl = 'https://switchboard.example.com';
const api = createSwitchboardApi(options);

afterEach(() => {
    vi.unstubAllGlobals();
});

test('a request without an answer is told from a mistake in the code', async () => {
    vi.stubGlobal('fetch', () => Promise.reject(new TypeError('Failed to fetch')));
    for (const lost of [answer(api.GET('/v1/me', { baseUrl })), fetchStream(options, '/v1/me')]) {
        const error = await lost.catch((reason: unknown) => reason);
        expect(error).toBeInstanceOf(UnreachableError);
        expect(isFinalError(error)).toBe(false);
    }
    const mistaken = {
        accessToken: () => {
            throw new TypeError('x is undefined');
        },
    };
    await expect(fetchStream(mistaken, '/v1/me')).rejects.toThrow('x is undefined');
});

test('a request that was given up is not a lost network', async () => {
    const given = new DOMException('Given up', 'AbortError');
    vi.stubGlobal('fetch', () => Promise.reject(given));
    await expect(fetchStream(options, '/v1/me')).rejects.toBe(given);
});

test('files go out and come back as they are', async () => {
    const sent: Request[] = [];
    vi.stubGlobal('fetch', async (request: Request) => {
        sent.push(request);
        return request.method === 'POST'
            ? Response.json({ id: 'file_1' }, { status: 201 })
            : new Response('a,b', { headers: { 'Content-Type': 'text/csv' } });
    });
    const body = new Blob(['a,b'], { type: 'text/csv' });
    const stored = await answer(
        api.POST('/v1/files', {
            baseUrl,
            params: { query: { name: 'a b.csv' } },
            body,
            bodySerializer: (content) => content,
        })
    );
    expect(stored.id).toBe('file_1');
    expect(sent[0]?.url).toBe('https://switchboard.example.com/v1/files?name=a%20b.csv');
    expect(await sent[0]?.text()).toBe('a,b');
    const params = { path: { id: 'agent_1', file_id: 'file_1' } };
    const content: Blob = await answer(
        api.GET('/v1/agents/{id}/files/{file_id}', { baseUrl, params, parseAs: 'blob' })
    );
    expect(await content.text()).toBe('a,b');
});
