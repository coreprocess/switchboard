import type { AgentSpec } from '@this/switchboard-api/types.ts';
import { expect, test } from 'vitest';
import { changedParts, partText } from './agentParts.ts';

const agent: AgentSpec = { name: 'ops', model: { id: 'm' }, system: 'One\nTwo', skills: [{ skill_id: 'skill_1' }] };

test('names exactly what changed', () => {
    expect(changedParts(agent, agent)).toEqual([]);
    expect(changedParts(agent, { ...agent, tools: [], description: null })).toEqual([]);
    expect(changedParts(agent, { ...agent, system: 'One', model: { id: 'm', effort: 'low' } })).toEqual([
        'model',
        'system',
    ]);
});

test('texts stay texts, and IDs get their names', () => {
    expect(partText(agent, 'system', new Map())).toBe('One\nTwo');
    expect(partText(agent, 'skills', new Map([['skill_1', 'reports']]))).toContain('"skill_1"  (reports)');
});
