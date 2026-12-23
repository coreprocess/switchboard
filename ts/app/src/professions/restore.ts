// An old version of a profession may name what was deleted since. The server refuses such a profession, so an old version
// comes back without it.

import { queryOptions } from '@tanstack/react-query';
import type { Profession, ProfessionSpec } from '@this/switchboard-api/types.ts';
import { countText } from '../agents/words.ts';
import { memoryStoresQuery, professionsQuery, skillsQuery } from '../queries.ts';
import { toForm, toSpec } from './professionForm.ts';

type Existing = { skills: { id: string }[]; stores: { id: string }[]; professions: { id: string }[] };

type Restorable = {
    spec: ProfessionSpec;
    /** What is left out, in words; nothing when everything still exists. */
    leftOut: string | undefined;
};

export function restorable(old: ProfessionSpec, { skills, stores, professions }: Existing): Restorable {
    const form = toForm(old);
    const existing = new Set([...skills, ...stores, ...professions].map(({ id }) => id));
    const kept = {
        skill_ids: form.skill_ids.filter((id) => existing.has(id)),
        memory: form.memory.filter(({ memory_store_id }) => existing.has(memory_store_id)),
        profession_ids: form.profession_ids.filter((id) => existing.has(id)),
    };
    const lost = [
        { count: form.skill_ids.length - kept.skill_ids.length, one: 'skill' },
        { count: form.memory.length - kept.memory.length, one: 'memory store' },
        { count: form.profession_ids.length - kept.profession_ids.length, one: 'startable profession' },
    ].filter(({ count }) => count > 0);
    return {
        spec: toSpec({ ...form, ...kept }),
        leftOut:
            lost.length === 0
                ? undefined
                : `Deleted since, and left out: ${lost.map(({ count, one }) => countText(count, one)).join(', ')}.`,
    };
}

/** What a version would bring back now. */
export const restorableQuery = (profession: Profession) =>
    queryOptions({
        queryKey: ['restorable', profession.id, profession.version],
        queryFn: async ({ client }) => {
            const { space_id } = profession;
            const [skills, stores, professions] = await Promise.all([
                client.fetchQuery(skillsQuery(space_id)),
                client.fetchQuery(memoryStoresQuery(space_id)),
                client.fetchQuery(professionsQuery(space_id)),
            ]);
            return restorable(profession, { skills, stores, professions });
        },
        gcTime: 0,
    });
