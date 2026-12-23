import { answer } from '@this/switchboard-api/client.ts';
import type { ProfessionSpec } from '@this/switchboard-api/types.ts';
import { api } from '../api.ts';

/** Saves a new version on top of the one it is based on; refused when there is a newer one. */
export function saveProfession(id: string, based_on: number, spec: ProfessionSpec) {
    return answer(api.PUT('/v1/professions/{id}', { params: { path: { id } }, body: { ...spec, based_on } }));
}
