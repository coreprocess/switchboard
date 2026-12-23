import { expect, test } from 'vitest';
import { byGroup } from './byGroup.ts';

test('channels stand under their team, everything by name', () => {
    const channel = (group_name: string, name: string) => ({
        id: `${group_name}-${name}`,
        name,
        group_name,
        created_at: '2026-01-01T10:00:00Z',
    });
    const groups = byGroup([channel('Support', 'ops'), channel('Data', 'logs'), channel('Support', 'alerts')]);
    expect(groups.map(({ name, channels }) => [name, channels.map((one) => one.name)])).toEqual([
        ['Data', ['logs']],
        ['Support', ['alerts', 'ops']],
    ]);
});
