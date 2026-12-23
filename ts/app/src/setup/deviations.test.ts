import type { MemoryRef, Setup } from '@this/switchboard-api/types.ts';
import { expect, test } from 'vitest';
import {
    changedList,
    changedText,
    completeDeviations,
    itself,
    listWithMode,
    setupProblem,
    storeOf,
    textWithMode,
} from './deviations.ts';

const SETUP: Setup = {
    environment_id: 'env_ops',
    model: { id: 'sol', effort: 'high' },
    system: 'Watch.',
    skill_ids: ['skill_a'],
    memory: [{ memory_store_id: 'store_a', access: 'read_only' }],
    profession_ids: [],
    reachable_over_mcp: true,
    reads_histories: false,
};

test('texts are inherited, extended or replaced', () => {
    expect(changedText('Watch.', undefined)).toBe('Watch.');
    expect(changedText('Watch.', { type: 'extend', text: 'Report.' })).toBe('Watch.\n\nReport.');
    expect(changedText('  ', { type: 'extend', text: 'Report.' })).toBe('Report.');
    expect(changedText('Watch.', { type: 'override', text: '' })).toBe('');
});

test('lists are extended or replaced, and the own entry counts', () => {
    expect(changedList(['a', 'b'], undefined, itself)).toEqual(['a', 'b']);
    expect(changedList(['a', 'b'], { type: 'extend', items: ['c', 'a'] }, itself)).toEqual(['a', 'b', 'c']);
    expect(changedList(['a', 'b'], { type: 'override', items: [] }, itself)).toEqual([]);
    const own: MemoryRef = { memory_store_id: 'store_a', access: 'read_write' };
    expect(changedList(SETUP.memory ?? [], { type: 'extend', items: [own] }, storeOf)).toEqual([own]);
});

test('another way of differing keeps what was there', () => {
    const extended = { type: 'extend', text: 'Report.' } as const;
    const replaced = textWithMode('Watch.', extended, 'override');
    expect(replaced).toEqual({ type: 'override', text: 'Watch.\n\nReport.' });
    expect(textWithMode('Watch.', replaced, 'extend')).toEqual(extended);
    expect(textWithMode('Watch.', extended, 'extend')).toBe(extended);
    expect(textWithMode('Watch.', extended, 'inherit')).toBeUndefined();
    expect(textWithMode('Watch.', undefined, 'extend')).toEqual({ type: 'extend', text: '' });

    const list = listWithMode(['a'], { type: 'extend', items: ['b'] }, 'override', itself);
    expect(list).toEqual({ type: 'override', items: ['a', 'b'] });
    expect(listWithMode(['a'], list, 'extend', itself)).toEqual({ type: 'extend', items: ['b'] });
    expect(listWithMode(['a'], list, 'inherit', itself)).toBeUndefined();
    const own: MemoryRef = { memory_store_id: 'store_a', access: 'read_write' };
    const changed = listWithMode(SETUP.memory ?? [], { type: 'override', items: [own] }, 'extend', storeOf);
    expect(changed?.items).toEqual([own]);
});

test('a setup of its own names everything', () => {
    expect(completeDeviations(SETUP)).toEqual({
        environment_id: 'env_ops',
        model: 'sol',
        effort: 'high',
        system: { type: 'override', text: 'Watch.' },
        skill_ids: { type: 'override', items: ['skill_a'] },
        memory: { type: 'override', items: SETUP.memory },
        profession_ids: { type: 'override', items: [] },
        reachable_over_mcp: true,
        reads_histories: false,
    });
    expect(completeDeviations({ ...SETUP, system: null }).system).toBeUndefined();
    expect(setupProblem(SETUP)).toBeUndefined();
    expect(setupProblem({ ...SETUP, environment_id: '' })).toContain('environment');
    expect(setupProblem({ ...SETUP, model: { id: '' } })).toContain('model');
});
