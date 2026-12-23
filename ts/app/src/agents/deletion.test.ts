import type { Agent } from '@this/switchboard-api/types.ts';
import { expect, test } from 'vitest';
import { lossText } from './deletion.ts';

const created_at = '2026-01-01T10:00:00Z';
const LEAD: Agent = {
    id: 'agent_1',
    space_id: 'space_1',
    crew_id: 'crew_1',
    name: 'Night watch',
    task: 'Look',
    source: { type: 'own' },
    deviations: {},
    revision: 1,
    sandbox_of: 'agent_1',
    status: 'sleeping',
    is_stopped: false,
    waiting_approvals: 0,
    running_calls: 0,
    loops: 0,
    channels: [],
    created_at,
    last_active_at: created_at,
};
const channel = { id: 'chan_ops', name: 'ops', group_name: 'Operations', created_at };
const thread = {
    agent_id: 'agent_2',
    channel_id: 'chan_ops',
    channel_name: 'ops',
    thread_id: 'thread_1',
    title: 'Night watch',
};

test('a warning names everything that goes with the agent and everyone below it', () => {
    const helper = { agent: { ...LEAD, id: 'agent_2', name: 'Reviewer', loops: 1 }, children: [] };
    const branch = { agent: { ...LEAD, loops: 1 }, children: [helper] };
    expect(lossText(branch, { channels: [channel], threads: [thread] })).toBe(
        'It takes with it: 1 agent below it (Reviewer); 2 loops; the channel “ops”; 1 registration for threads.'
    );
    expect(lossText({ agent: LEAD, children: [] }, { channels: [], threads: [] })).toBeUndefined();
});
