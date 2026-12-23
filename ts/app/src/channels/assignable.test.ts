import type { CrewView } from '@this/switchboard-api/types.ts';
import { expect, test } from 'vitest';
import { assignable } from './assignable.ts';

const created_at = '2026-01-01T10:00:00Z';
const LEAD: CrewView['agents'][number] = {
    id: 'agent_1',
    space_id: 'space_1',
    crew_id: 'crew_1',
    name: 'Night watch',
    task: '',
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
const usage = {
    input_tokens: 0,
    cache_read_input_tokens: 0,
    cache_creation_input_tokens: 0,
    output_tokens: 0,
    list_cost_usd: 0,
};
const VIEW: CrewView = {
    crew: { id: 'crew_1', space_id: 'space_1', lead_id: 'agent_1', spent_usd: 0, usage, created_at },
    agents: [LEAD, { ...LEAD, id: 'agent_2', caller_id: 'agent_1', name: 'Reviewer' }],
};

test('offers the agents whose own name or ID matches, with their crew', () => {
    expect(assignable([VIEW], '')).toHaveLength(2);
    expect(assignable([VIEW], 'review')).toEqual([
        { value: 'agent_2', label: 'Reviewer (crew of Night watch), agent_2' },
    ]);
    expect(assignable([VIEW], 'watch')).toEqual([{ value: 'agent_1', label: 'Night watch, agent_1' }]);
    expect(assignable([VIEW], 'agent_2').map(({ value }) => value)).toEqual(['agent_2']);
});
