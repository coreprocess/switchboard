import type { Agent } from '@this/switchboard-api/types.ts';
import { expect, test } from 'vitest';
import { inheritedFrom, modelOf, originText } from './origins.ts';

const professions = [{ id: 'prof_1', name: 'ops', model: { id: 'sol' } }];

const LEAD: Agent = {
    id: 'agent_1',
    space_id: 'space_1',
    crew_id: 'crew_1',
    name: 'Watch',
    task: 'Look',
    source: { type: 'profession', profession_id: 'prof_1' },
    deviations: {},
    revision: 1,
    sandbox_of: 'agent_1',
    status: 'sleeping',
    is_stopped: false,
    waiting_approvals: 0,
    running_calls: 0,
    loops: 0,
    channels: [],
    created_at: '2026-01-01T10:00:00Z',
    last_active_at: '2026-01-01T10:00:00Z',
};
const helper: Agent = { ...LEAD, id: 'agent_2', caller_id: 'agent_1', name: 'Helper', source: { type: 'caller' } };

test('says where an agent has its setup from', () => {
    const own: Agent = { ...LEAD, source: { type: 'own' } };
    expect([LEAD, helper, own].map((agent) => originText(agent, [LEAD, helper], professions))).toEqual([
        'ops',
        'Like Watch',
        'No profession',
    ]);
    expect(inheritedFrom(LEAD, [], professions)).toBe('the profession “ops”');
    expect(inheritedFrom(helper, [LEAD], professions)).toBe('the agent “Watch”');
    expect(inheritedFrom(own, [], professions)).toBeUndefined();
});

test('the model is the first one named on the way to the source', () => {
    expect(modelOf(helper, [LEAD, helper], professions)).toBe('sol');
    const changed = { ...LEAD, deviations: { model: 'astra' } };
    expect(modelOf(helper, [changed, helper], professions)).toBe('astra');
    expect(modelOf({ ...LEAD, source: { type: 'own' } }, [], professions)).toBeUndefined();
});
