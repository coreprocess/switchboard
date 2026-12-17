// An agent's definition as texts that can be compared line by line.

import type { AgentSpec } from '@this/switchboard-api/types.ts';
import { toForm, toSpec } from './agentForm.ts';

export type Part = keyof AgentSpec;

export const PART_NAMES: Record<Part, string> = {
    name: 'Name',
    description: 'Description',
    model: 'Model',
    system: 'Instructions',
    tools: 'Tools',
    mcp_servers: 'MCP servers',
    skills: 'Skills',
    multiagent: 'Other agents',
    metadata: 'Metadata',
};

export const ALL_PARTS = Object.keys(PART_NAMES) as Part[];

/** Names of skills and agents by their IDs. */
export type Names = ReadonlyMap<string, string>;

/** Puts the name behind an ID, so that a reader knows what it stands for. */
function withNames(json: string, names: Names): string {
    return json.replace(/"((?:skill|agent)_\w+)"(,?)$/gm, (line, id: string, comma: string) => {
        const name = names.get(id);
        return name === undefined ? line : `"${id}"${comma}  (${name})`;
    });
}

/** Texts stay as they are written; everything with a structure becomes indented JSON. */
export function partText(spec: AgentSpec, part: Part, names: Names): string {
    const value = toSpec(toForm(spec))[part];
    if (value === undefined) {
        return '';
    }
    return typeof value === 'string' ? value : withNames(JSON.stringify(value, null, 2), names);
}

export function changedParts(before: AgentSpec, after: AgentSpec): Part[] {
    const none: Names = new Map();
    return ALL_PARTS.filter((part) => partText(before, part, none) !== partText(after, part, none));
}
