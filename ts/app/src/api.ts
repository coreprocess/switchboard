import { type ClientOptions, createSwitchboardApi, fetchRaw } from '@this/switchboard-api/client.ts';

const options: ClientOptions = { accessToken: async () => undefined };

/** Names where the token of every request comes from, as soon as someone signed in. */
export function setTokenSource(accessToken: ClientOptions['accessToken']) {
    options.accessToken = accessToken;
}

export const api = createSwitchboardApi(options);

export async function uploadFile(file: File): Promise<string> {
    const response = await fetchRaw(options, `/v1/files?name=${encodeURIComponent(file.name)}`, {
        method: 'POST',
        headers: { 'Content-Type': file.type || 'application/octet-stream' },
        body: file,
    });
    const { id }: { id: string } = await response.json();
    return id;
}

export async function fileContent(id: string): Promise<Blob> {
    const response = await fetchRaw(options, `/v1/files/${encodeURIComponent(id)}/content`);
    return response.blob();
}

export function sessionStream(id: string, afterSeq: number, signal: AbortSignal): Promise<Response> {
    const path = `/v1/sessions/${encodeURIComponent(id)}/events/stream?after_seq=${afterSeq}`;
    return fetchRaw(options, path, { signal });
}
