import type { ProfessionSpec } from '@this/switchboard-api/types.ts';
import { expect, test } from 'vitest';
import { NEW_PROFESSION, professionProblem, toForm, toSpec } from './professionForm.ts';

const SPEC: ProfessionSpec = {
    name: 'ops',
    description: 'Watches',
    environment_id: 'env_1',
    model: { id: 'sol', effort: 'high' },
    system: 'Watch.\n',
    skill_ids: ['skill_1'],
    memory: [{ memory_store_id: 'store_1', access: 'read_only' }],
    profession_ids: [],
    reachable_over_mcp: true,
    reads_histories: false,
    budget: { max_list_cost_usd: 5, period: 'day' },
};

test('a profession survives being edited', () => {
    expect(toSpec(toForm(SPEC))).toEqual(SPEC);
});

test('empty texts and amounts are left out', () => {
    const spec = toSpec(toForm({ ...SPEC, description: ' ', system: '\n', budget: undefined }));
    expect([spec.description, spec.system, spec.budget]).toEqual([undefined, undefined, undefined]);
});

test('says what is missing, one thing at a time', () => {
    expect(professionProblem(NEW_PROFESSION)).toContain('name');
    expect(professionProblem({ ...NEW_PROFESSION, name: 'ops' })).toContain('environment');
    expect(professionProblem(toForm(SPEC))).toBeUndefined();
    const broken = { ...toForm(SPEC), budget: { amount: '-1', period: 'day' } as const };
    expect(professionProblem(broken)).toContain('budget');
});
