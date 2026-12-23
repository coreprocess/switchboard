import { answer } from '@this/switchboard-api/client.ts';
import type { Credential } from '@this/switchboard-api/types.ts';
import { api } from '../api.ts';

/** Stores a secret for the credential as the person sees it: for its hosts and no others. */
export function storeSecret({ id, revision }: Credential, token: string) {
    const body = { token, based_on: revision };
    return answer(api.PUT('/v1/credentials/{id}/secret', { params: { path: { id } }, body }));
}
