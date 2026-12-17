// What the agent editor works on, and the way from an agent's definition and back.

import type { AgentRef, AgentSpec, ModelConfig, SkillRef, Tool } from '@this/switchboard-api/types.ts';
import { ALLOW_ALL, type ToolRules } from './toolRules.ts';

/** The tools every agent toolset offers; they act inside the session's sandbox. */
export const BUILT_IN_TOOLS = ['bash', 'read', 'write', 'edit', 'glob', 'grep', 'web_fetch'] as const;

export type ServerDraft = { key: number; name: string; url: string };

export type ToolDraft =
    | { kind: 'built_in'; key: number; rules: ToolRules }
    /** Belongs to a server by key: names change while they are typed. */
    | { kind: 'mcp'; key: number; serverKey: number; rules: ToolRules }
    | { kind: 'custom'; key: number; name: string; description: string; schema: string };

/** Everything as the fields show it. Tools stay in one list, so their order survives. */
export type AgentForm = {
    name: string;
    description: string;
    model: ModelConfig;
    system: string;
    tools: ToolDraft[];
    servers: ServerDraft[];
    skills: SkillRef[];
    advisor: ModelConfig | undefined;
    inlineSubagents: boolean;
    subagents: AgentRef[];
    metadata: [string, string][];
};

let lastKey = 0;

/** A name for a list entry that lasts as long as the page. */
export function newKey(): number {
    lastKey += 1;
    return lastKey;
}

const EMPTY_SCHEMA = { type: 'object', properties: {}, required: [] };

export function newCustomTool(): ToolDraft {
    const schema = JSON.stringify(EMPTY_SCHEMA, null, 2);
    return { kind: 'custom', key: newKey(), name: '', description: '', schema };
}

export const NEW_AGENT: AgentSpec = {
    name: '',
    model: { id: '' },
    tools: [{ type: 'agent_toolset_20260401' }],
};

type Toolset = Extract<Tool, { default_config?: unknown }>;

function toRules({ default_config, configs = [] }: Toolset): ToolRules {
    return { defaults: { ...ALLOW_ALL.defaults, ...default_config }, configs };
}

export function toForm(spec: AgentSpec): AgentForm {
    const servers = (spec.mcp_servers ?? []).map(({ name, url }) => ({ key: newKey(), name, url }));
    const tools = (spec.tools ?? []).map((tool): ToolDraft => {
        const key = newKey();
        switch (tool.type) {
            case 'agent_toolset_20260401':
                return { kind: 'built_in', key, rules: toRules(tool) };
            case 'mcp_toolset': {
                const server = servers.find(({ name }) => name === tool.mcp_server_name);
                if (server !== undefined) {
                    return { kind: 'mcp', key, serverKey: server.key, rules: toRules(tool) };
                }
                // shown with an empty address, so that it can be completed
                const missing = { key: newKey(), name: tool.mcp_server_name, url: '' };
                servers.push(missing);
                return { kind: 'mcp', key, serverKey: missing.key, rules: toRules(tool) };
            }
            case 'custom': {
                const { name, description, input_schema } = tool;
                return { kind: 'custom', key, name, description, schema: JSON.stringify(input_schema, null, 2) };
            }
        }
    });
    const { advisor, inline_subagents = false, subagents = [] } = spec.multiagent ?? {};
    return {
        name: spec.name,
        description: spec.description ?? '',
        model: spec.model,
        system: spec.system ?? '',
        tools,
        servers,
        skills: spec.skills ?? [],
        advisor: advisor ?? undefined,
        inlineSubagents: inline_subagents,
        subagents,
        metadata: Object.entries(spec.metadata ?? {}),
    };
}

function toToolset({ defaults, configs }: ToolRules) {
    return { default_config: defaults, configs };
}

function parseSchema(text: string): unknown {
    try {
        return JSON.parse(text);
    } catch {
        // the field says what is wrong with it
        return text;
    }
}

/** What is wrong with the text of a tool's input schema. */
export function schemaProblem(text: string): string | undefined {
    const schema = parseSchema(text);
    if (typeof schema === 'string') {
        return 'This is not valid JSON.';
    }
    const isObject = typeof schema === 'object' && schema !== null && 'type' in schema && schema.type === 'object';
    return isObject ? undefined : 'The schema must be of type “object”.';
}

const optional = (text: string) => (text.trim() === '' ? undefined : text);

export function toSpec(form: AgentForm): AgentSpec {
    const serverName = (key: number) => form.servers.find((server) => server.key === key)?.name ?? '';
    return {
        name: form.name.trim(),
        description: optional(form.description),
        model: form.model,
        system: optional(form.system),
        tools: form.tools.map((tool): Tool => {
            switch (tool.kind) {
                case 'built_in': {
                    const { defaults, configs } = tool.rules;
                    // an entry that changes nothing is left over from switching something back
                    const changes = configs.filter(
                        ({ enabled, permission_policy }) => enabled != null || permission_policy
                    );
                    return { type: 'agent_toolset_20260401', ...toToolset({ defaults, configs: changes }) };
                }
                case 'mcp':
                    return {
                        type: 'mcp_toolset',
                        mcp_server_name: serverName(tool.serverKey),
                        ...toToolset(tool.rules),
                    };
                case 'custom': {
                    const { name, description, schema } = tool;
                    return { type: 'custom', name: name.trim(), description, input_schema: parseSchema(schema) };
                }
            }
        }),
        mcp_servers: form.servers.map(({ name, url }) => ({ name, url: url.trim() })),
        skills: form.skills,
        multiagent: {
            ...(form.advisor && { advisor: form.advisor }),
            inline_subagents: form.inlineSubagents,
            subagents: form.subagents,
        },
        metadata: Object.fromEntries(form.metadata.filter(([name]) => name.trim() !== '')),
    };
}

export function isSameSpec(one: AgentSpec, other: AgentSpec): boolean {
    return JSON.stringify(toSpec(toForm(one))) === JSON.stringify(toSpec(toForm(other)));
}

type Part = keyof AgentSpec;
const PARTS: Part[] = [
    'name',
    'description',
    'model',
    'system',
    'tools',
    'mcp_servers',
    'skills',
    'multiagent',
    'metadata',
];

/**
 * Puts a person's changes on top of a newer version that someone else saved. `clashes` names what both changed: there
 * the person's own text stays.
 */
export function mergeSpecs(base: AgentSpec, mine: AgentSpec, theirs: AgentSpec) {
    const normal = (spec: AgentSpec) => toSpec(toForm(spec));
    const [start, own, newer] = [normal(base), normal(mine), normal(theirs)] as const;
    const differs = (part: Part, one: AgentSpec, other: AgentSpec) =>
        JSON.stringify(one[part]) !== JSON.stringify(other[part]);
    const changed = PARTS.filter((part) => differs(part, start, own));
    const clashes = changed.filter((part) => differs(part, start, newer) && differs(part, own, newer));
    const kept = Object.fromEntries(changed.map((part) => [part, own[part]]));
    return { spec: { ...newer, ...kept } satisfies AgentSpec, clashes };
}
