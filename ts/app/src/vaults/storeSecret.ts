import { answer } from '@this/switchboard-api/client.ts';
import { api } from '../api.ts';

export function storeSecret(credentialId: string, token: string) {
    return answer(api.PUT('/v1/credentials/{id}/secret', { params: { path: { id: credentialId } }, body: { token } }));
}
