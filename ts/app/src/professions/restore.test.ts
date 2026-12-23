import type { ProfessionSpec } from '@this/switchboard-api/types.ts';
import { expect, test } from 'vitest';
import { restorable } from './restore.ts';

const OLD: ProfessionSpec = {
    name: 'ops',
    environment_id: 'env_1',
    model: { id: 'sol' },
    skill_ids: ['skill_1', 'skill_2'],
    memory: [{ memory_store_id: 'store_1', access: 'read_only' }],
    profession_ids: ['prof_1'],
};

const ids = (...all: string[]) => all.map((id) => ({ id }));

test('an old version comes back as it was while everything in it exists', () => {
    const { spec, leftOut } = restorable(OLD, {
        skills: ids('skill_1', 'skill_2'),
        stores: ids('store_1'),
        professions: ids('prof_1'),
    });
    expect(spec).toMatchObject(OLD);
    expect(leftOut).toBeUndefined();
});

test('what was deleted since is left out, and named', () => {
    const { spec, leftOut } = restorable(OLD, { skills: ids('skill_2'), stores: [], professions: [] });
    expect(spec).toMatchObject({ skill_ids: ['skill_2'], memory: [], profession_ids: [] });
    expect(leftOut).toContain('1 skill, 1 memory store, 1 startable profession');
});
