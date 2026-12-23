import { answer, type ClientOptions, createSwitchboardApi, fetchStream } from '@this/switchboard-api/client.ts';

const options: ClientOptions = { accessToken: async () => undefined };

/** Names where the token of every request comes from, as soon as someone signed in. */
export function setTokenSource(accessToken: ClientOptions['accessToken']) {
    options.accessToken = accessToken;
}

export const api = createSwitchboardApi(options);

export async function uploadFile(file: File): Promise<string> {
    const { id } = await answer(
        api.POST('/v1/files', {
            params: { query: { name: file.name } },
            headers: { 'Content-Type': file.type || 'application/octet-stream' },
            body: file,
            bodySerializer: (content) => content,
        })
    );
    return id;
}

/** A file is read through an agent that knows it. */
export function fileContent(agentId: string, id: string): Promise<Blob> {
    const params = { path: { id: agentId, file_id: id } };
    return answer(api.GET('/v1/agents/{id}/files/{file_id}', { params, parseAs: 'blob' }));
}

/** A file an agent posted elsewhere, by the token in its link. */
export function postedFile(token: string): Promise<Blob> {
    return answer(api.GET('/v1/posted_files/{token}', { params: { path: { token } }, parseAs: 'blob' }));
}

export function agentStream(id: string, afterSeq: number, signal: AbortSignal): Promise<Response> {
    const path = `/v1/agents/${encodeURIComponent(id)}/stream?after_seq=${afterSeq}`;
    return fetchStream(options, path, { signal });
}
