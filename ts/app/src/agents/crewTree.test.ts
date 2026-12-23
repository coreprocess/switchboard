import type { Agent, CrewView } from '@this/switchboard-api/types.ts';
import { expect, test } from 'vitest';
import { type Branch, canBeStopped, descendantsOf, findBranch, foldIdle, toTree } from './crewTree.ts';

const START = Date.parse('2026-01-01T10:00:00Z');

function agent(number: number, caller?: number, change: Partial<Agent> = {}): Agent {
    const created_at = new Date(START + number * 1000).toISOString();
    return {
        id: `agent_${number}`,
        space_id: 'space_1',
        crew_id: 'crew_1',
        caller_id: caller === undefined ? undefined : `agent_${caller}`,
        name: `Agent ${number}`,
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
        ...change,
    };
}

function crew(...agents: Agent[]): CrewView {
    const usage = {
        input_tokens: 0,
        cache_read_input_tokens: 0,
        cache_creation_input_tokens: 0,
        output_tokens: 0,
        list_cost_usd: 0,
    };
    const created_at = new Date(START).toISOString();
    return { crew: { id: 'crew_1', space_id: 'space_1', lead_id: 'agent_1', spent_usd: 0, usage, created_at }, agents };
}

const shape = ({ agent: { id }, children }: Branch): string =>
    children.length === 0 ? id.slice(6) : `${id.slice(6)}(${children.map(shape).join(' ')})`;

test('everyone stands below who started them, oldest first', () => {
    const tree = toTree(crew(agent(4, 2), agent(3, 1), agent(2, 1), agent(1)));
    expect(tree && shape(tree)).toBe('1(2(4) 3)');
    expect(tree && descendantsOf(tree)).toHaveLength(3);
    expect(tree && findBranch(tree, 'agent_2')?.children).toHaveLength(1);
    expect(tree && findBranch(tree, 'agent_9')).toBeUndefined();
});

test('a missing caller hides nobody, and without a lead there is no tree', () => {
    const tree = toTree(crew(agent(1), agent(5, 4)));
    expect(tree && shape(tree)).toBe('1(5)');
    expect(toTree(crew(agent(2, 1)))).toBeUndefined();
});

test('a large crew shows who is busy, with everyone above them', () => {
    const idle = [4, 5, 6, 7].map((number) => agent(number, 1));
    const busy = [agent(3, 2, { waiting_approvals: 1 }), agent(8, 1, { running_calls: 1 })];
    const tree = toTree(crew(agent(1), agent(2, 1), ...busy, ...idle, agent(9, 1, { channels: ['ops'] })));
    const folded = tree && foldIdle(tree);
    expect(folded && shape(folded.tree)).toBe('1(2(3) 8 9)');
    expect(folded?.hidden).toBe(4);
    const small = toTree(crew(agent(1), agent(2, 1)));
    expect(small && foldIdle(small)).toEqual({ tree: small, hidden: 0 });
});

test('an agent that sleeps can be stopped while something of it goes on', () => {
    expect(canBeStopped(agent(1))).toBe(false);
    expect(canBeStopped(agent(1, undefined, { running_calls: 1 }))).toBe(true);
    expect(canBeStopped(agent(1, undefined, { loops: 1 }))).toBe(true);
    expect(canBeStopped(agent(1, undefined, { loops: 1, is_stopped: true }))).toBe(false);
});
