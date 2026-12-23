import { answer } from '@this/switchboard-api/client.ts';
import { api } from '../api.ts';

/** What a file that must not exist yet is based on. */
export const ABSENT = '';

/** Writes a file, if it still holds what the change is based on. */
export function writeMemory(storeId: string, path: string, content: string, expectedHash: string) {
    const params = { path: { id: storeId }, query: { path } };
    const body = { content, expected_sha256: expectedHash };
    return answer(api.PUT('/v1/memory-stores/{id}/memory', { params, body }));
}

export function deleteMemory(storeId: string, path: string, expectedHash: string) {
    const params = { path: { id: storeId }, query: { path, expected_sha256: expectedHash } };
    return answer(api.DELETE('/v1/memory-stores/{id}/memory', { params }));
}
