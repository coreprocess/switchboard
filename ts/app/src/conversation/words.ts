// What senders, calls and states are called in front of people.

import type { MessageArtifact, ProblemKind, Sender } from '@this/switchboard-api/types.ts';
import { formatBytes } from '../ui/format.ts';
import type { Call } from './conversation.ts';

const MAX_SUMMARY = 140;
/** What says most about a call, in this order. */
const TELLING = ['command', 'file_path', 'pattern', 'path', 'url', 'query', 'question', 'message', 'name', 'agent_id'];

/** What went wrong, and whether the agent goes on without anyone doing something about it. */
const PROBLEMS: Record<ProblemKind, { title: string; isMinor?: true }> = {
    model_overloaded: { title: 'The model is overloaded' },
    model_rate_limited: { title: 'The model gets too many requests' },
    model_request_failed: { title: 'A request to the model failed' },
    mcp_connection_failed: { title: 'An MCP server cannot be used', isMinor: true },
    mcp_authentication_failed: { title: 'An MCP server needs a sign-in', isMinor: true },
    sandbox_failed: { title: 'The sandbox failed' },
    sandbox_replaced: { title: 'The agent has a new sandbox', isMinor: true },
    memory_conflict: { title: 'Someone else changed the memory, too', isMinor: true },
    internal: { title: 'Something failed inside Switchboard' },
};

export function problemLook({ problem, isRetrying }: { problem: ProblemKind; isRetrying: boolean }) {
    const { title, isMinor } = PROBLEMS[problem];
    return {
        title: isRetrying ? `${title}; trying again.` : `${title}.`,
        intent: isRetrying || isMinor ? ('warning' as const) : ('error' as const),
    };
}

/** Who wrote a message. */
export function senderName(from: Sender): string {
    switch (from.type) {
        case 'person':
        case 'mcp_client':
            return from.person.name;
        case 'agent':
            return from.name;
        case 'loop':
            return 'Loop';
        case 'integration':
            return from.person?.name ?? 'Unknown sender';
        case 'switchboard':
            return 'Switchboard';
    }
}

/** On which way a message came; nothing where the sender says it all. */
export function senderWay(from: Sender): string | undefined {
    switch (from.type) {
        case 'mcp_client':
            return 'over MCP';
        case 'agent':
            return 'agent';
        case 'loop':
            return 'the agent reminds itself';
        case 'integration':
            return from.place;
        case 'person':
        case 'switchboard':
            return undefined;
    }
}

/** A text inside a tool's input, which a model wrote and may look like anything. */
function field(input: unknown, name: string): string | undefined {
    if (typeof input !== 'object' || input === null) {
        return undefined;
    }
    const value: unknown = Object.entries(input).find(([key]) => key === name)?.[1];
    return typeof value === 'string' ? value : undefined;
}

/** One line about a tool call's input. */
export function callSummary({ input }: Pick<Call, 'input'>): string {
    const telling = TELLING.map((name) => field(input, name)).find((value) => value !== undefined);
    const text = telling ?? JSON.stringify(input) ?? '';
    const line = text.replace(/\s+/g, ' ').trim();
    if (line === '{}') {
        return '';
    }
    return line.length > MAX_SUMMARY ? `${line.slice(0, MAX_SUMMARY)}…` : line;
}

export function callTitle({ name, server }: Pick<Call, 'name' | 'server'>): string {
    return server === undefined ? name : `${server}: ${name}`;
}

export function fileLabel({ name, size_bytes }: { name: string; size_bytes: number }): string {
    return `${name} (${formatBytes(size_bytes)})`;
}

/** Why the agent did not get an artifact. */
const NOT_GIVEN: Record<Exclude<MessageArtifact['outcome'], 'given'>, string> = {
    no_access: 'whoever wrote the message cannot open it',
    ended: 'it has expired or was deleted',
    unknown: 'there is no such artifact',
    unavailable: 'Lighttable did not answer; send the address again',
};

/** What an agent may do with an artifact whose address someone sent it. */
export function artifactNote({ outcome, details }: MessageArtifact): string {
    if (outcome !== 'given') {
        return `The agent did not get this artifact: ${NOT_GIVEN[outcome]}.`;
    }
    return details?.right === 'edit' ? 'The agent may read and edit it.' : 'The agent may read it.';
}
