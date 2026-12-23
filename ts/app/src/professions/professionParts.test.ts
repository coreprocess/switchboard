import type { ProfessionSpec } from '@this/switchboard-api/types.ts';
import { expect, test } from 'vitest';
import { changedParts, partText } from './professionParts.ts';

const ops: ProfessionSpec = {
    name: 'ops',
    environment_id: 'env_1',
    model: { id: 'sol' },
    system: 'One\nTwo',
    skill_ids: ['skill_1', 'skill_2'],
    memory: [{ memory_store_id: 'store_1', access: 'read_only', instructions: 'Read first.' }],
};

test('names exactly what changed', () => {
    expect(changedParts(ops, ops)).toEqual([]);
    expect(changedParts(ops, { ...ops, profession_ids: [], description: null })).toEqual([]);
    const changed = { ...ops, system: 'One', model: { id: 'sol', effort: 'low' as const } };
    expect(changedParts(ops, changed)).toEqual(['model', 'system']);
});

test('IDs get their names, and lists one line for each entry', () => {
    const names = new Map([
        ['env_1', 'python'],
        ['skill_1', 'reports'],
        ['store_1', 'notes'],
    ]);
    expect(partText(ops, 'system', names)).toBe('One\nTwo');
    expect(partText(ops, 'environment_id', names)).toBe('python');
    expect(partText(ops, 'skill_ids', names)).toBe('reports\nskill_2');
    expect(partText(ops, 'memory', names)).toBe('notes, read only: Read first.');
    expect(partText(ops, 'budget', names)).toBe('No limit');
    const limited: ProfessionSpec = { ...ops, budget: { max_list_cost_usd: 5, period: 'day' } };
    expect(partText(limited, 'budget', names)).toBe('$5.00 per day');
});
