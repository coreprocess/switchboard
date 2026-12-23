import type { SpaceSpec } from '@this/switchboard-api/types.ts';
import { cleanLines } from '../ui/fields.tsx';

/** What the server takes and what it chooses itself. */
const DAYS = { min: 1, max: 3650, usual: 90 };

/** A workspace while someone edits it; a number is text until it is saved. */
type SpaceForm = { name: string; days: string; servers: string[] };

export const SPACE_NAMES: Record<keyof SpaceForm, string> = {
    name: 'Name',
    days: 'Days until unused agents are deleted',
    servers: 'Allowed MCP servers',
};

export function toForm({ name, retention_days, mcp_servers }: SpaceSpec): SpaceForm {
    return { name, days: String(retention_days ?? DAYS.usual), servers: mcp_servers ?? [] };
}

export function toSpec({ name, days, servers }: SpaceForm): SpaceSpec {
    return { name: name.trim(), retention_days: Number(days), mcp_servers: cleanLines(servers) };
}

export function daysProblem(days: string): string | undefined {
    const count = Number(days);
    return Number.isInteger(count) && count >= DAYS.min && count <= DAYS.max
        ? undefined
        : `A whole number from ${DAYS.min} to ${DAYS.max}`;
}

export function spaceProblem({ name, days }: SpaceForm): string | undefined {
    return name.trim() === '' ? 'Give it a name first' : daysProblem(days);
}

export function retentionText(days: number = DAYS.usual): string {
    return days === 1 ? '1 day' : `${days} days`;
}
