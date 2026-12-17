import type { AgentSpec } from '@this/switchboard-api/types.ts';
import { expect, test } from 'vitest';
import { isSameSpec, mergeSpecs, NEW_AGENT, schemaProblem, toForm, toSpec } from './agentForm.ts';

const allow = { type: 'always_allow' } as const;
const ask = { type: 'always_ask' } as const;

const FULL: AgentSpec = {
    name: 'ops',
    description: 'Looks after the service',
    model: { id: 'large', effort: 'high' },
    system: '# Ops\n\n  Indented, with trailing space \n',
    tools: [
        {
            type: 'custom',
            name: 'show_card',
            description: 'Shows a card',
            input_schema: { type: 'object', properties: { b: {}, a: {} } },
        },
        {
            type: 'mcp_toolset',
            mcp_server_name: 'logs',
            default_config: { enabled: false, permission_policy: allow },
            configs: [{ name: 'query', enabled: true }, { name: 'later' }],
        },
        {
            type: 'agent_toolset_20260401',
            default_config: { enabled: true, permission_policy: allow },
            configs: [{ name: 'bash', permission_policy: ask }],
        },
    ],
    mcp_servers: [
        { name: 'logs', url: 'https://logs.example.com/mcp' },
        { name: 'unused', url: 'https://unused.example.com/mcp' },
    ],
    skills: [{ skill_id: 'skill_1' }, { skill_id: 'skill_2', version: 3 }],
    multiagent: {
        advisor: { id: 'larger', effort: 'max' },
        inline_subagents: true,
        subagents: [{ id: 'agent_1', version: 2 }, { id: 'agent_2' }],
    },
    metadata: { team: 'ops' },
};

test('an agent survives the way through the form', () => {
    expect(toSpec(toForm(FULL))).toEqual(FULL);
});

test('what an agent leaves out gets its default', () => {
    expect(toSpec(toForm({ name: 'small', model: { id: 'm' }, tools: [{ type: 'agent_toolset_20260401' }] }))).toEqual({
        name: 'small',
        model: { id: 'm' },
        tools: [
            {
                type: 'agent_toolset_20260401',
                default_config: { enabled: true, permission_policy: allow },
                configs: [],
            },
        ],
        mcp_servers: [],
        skills: [],
        multiagent: { inline_subagents: false, subagents: [] },
        metadata: {},
    });
});

test('a toolset follows the new name of its server', () => {
    const form = toForm(FULL);
    const servers = form.servers.map((server) => (server.name === 'logs' ? { ...server, name: 'journal' } : server));
    expect(toSpec({ ...form, servers }).tools?.[1]).toMatchObject({ mcp_server_name: 'journal' });
});

test('a toolset without a server brings a server to complete', () => {
    const form = toForm({ ...NEW_AGENT, tools: [{ type: 'mcp_toolset', mcp_server_name: 'lost' }] });
    expect(form.servers).toMatchObject([{ name: 'lost', url: '' }]);
});

test('texts that are no schema are told apart', () => {
    expect(schemaProblem('{"type": "object"}')).toBeUndefined();
    expect(schemaProblem('{"type": ')).toContain('JSON');
    expect(schemaProblem('{"type": "string"}')).toContain('object');
    expect(schemaProblem('null')).toContain('object');
});

test('equal definitions are equal however they are written', () => {
    expect(
        isSameSpec({ name: 'a', model: { id: 'm' } }, { name: 'a', model: { id: 'm' }, tools: [], description: null })
    ).toBe(true);
    expect(isSameSpec({ name: 'a', model: { id: 'm' } }, { name: 'a', model: { id: 'm', effort: 'low' } })).toBe(false);
});

test('changes of two people come together, and a clash keeps the own text', () => {
    const mine = { ...FULL, system: 'Mine', skills: [] };
    const theirs = { ...FULL, system: 'Theirs', description: 'New words' };
    const { spec, clashes } = mergeSpecs(FULL, mine, theirs);
    expect(spec).toEqual({ ...FULL, system: 'Mine', skills: [], description: 'New words' });
    expect(clashes).toEqual(['system']);
    expect(mergeSpecs(FULL, theirs, theirs).clashes).toEqual([]);
    // removing a text is a change as well
    expect(mergeSpecs(FULL, { ...FULL, description: undefined }, FULL).spec.description).toBeUndefined();
});
