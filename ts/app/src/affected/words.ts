import type { Affected } from '@this/switchboard-api/types.ts';

function list(names: string[]): string {
    const quoted = names.map((name) => `“${name}”`);
    const last = quoted.pop();
    return quoted.length === 0 ? `${last}` : `${quoted.join(', ')} and ${last}`;
}

/** Who works with something now; nothing when nobody does. */
export function affectedText({ agents, professions }: Affected): string | undefined {
    const parts = [
        agents === 0 ? undefined : agents === 1 ? '1 agent' : `${agents} agents`,
        professions.length === 0
            ? undefined
            : `${professions.length === 1 ? 'the profession' : 'the professions'} ${list(professions)}`,
    ].filter((part) => part !== undefined);
    if (parts.length === 0) {
        return undefined;
    }
    const isOne = agents + professions.length === 1;
    return `${parts.join(' and ')} ${isOne ? 'works' : 'work'} with it now.`;
}

/** What to say before a change is saved; nothing when no agent feels it. */
export function savingText(affected: Affected): string | undefined {
    const { agents } = affected;
    if (agents === 0) {
        return undefined;
    }
    return agents === 1
        ? '1 agent works with it and follows the change from its next step on.'
        : `${agents} agents work with it and follow the change from their next step on.`;
}
