import { expect, test } from 'vitest';
import { mergeChanges } from './mergeChanges.ts';

const base = { name: 'ops', description: 'Old', hosts: ['a.example.com'] };

test('changes to different fields come together', () => {
    const mine = { ...base, description: 'Mine' };
    const theirs = { ...base, hosts: ['b.example.com'] };
    expect(mergeChanges(base, mine, theirs)).toEqual({
        merged: { name: 'ops', description: 'Mine', hosts: ['b.example.com'] },
        clashes: [],
    });
});

test('where both changed the same field, the own value stays and is named', () => {
    const mine = { ...base, description: 'Mine', hosts: [] };
    const theirs = { ...base, description: 'Theirs', hosts: [] };
    expect(mergeChanges(base, mine, theirs)).toEqual({ merged: mine, clashes: ['description'] });
});
