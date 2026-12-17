// What states and reasons are called in front of people.

import type { SessionStatus, StopReason } from '@this/switchboard-api/types.ts';
import { formatBytes } from '../ui/format.ts';
import { type Call, field } from './conversation.ts';

const MAX_SUMMARY = 140;
/** What says most about a call, in this order. */
const TELLING = ['command', 'file_path', 'pattern', 'path', 'url', 'query', 'question', 'prompt', 'name', 'agent'];

export function stopText(reason: StopReason): string {
    switch (reason.type) {
        case 'end_turn':
            return 'The agent is done';
        case 'requires_action':
            return 'The agent waits for an answer';
        case 'retries_exhausted':
            return 'Stopped: the model could not be reached';
        case 'budget_reached':
            return 'Stopped: the budget is used up';
        case 'refusal':
            return reason.explanation
                ? `The model declined to go on: ${reason.explanation}`
                : 'The model declined to go on';
    }
}

type Look = { text: string; color: 'brand' | 'success' | 'warning' | 'danger' | 'informative' };

export function statusLook(status: SessionStatus, reason: StopReason | null | undefined): Look {
    if (status === 'running') {
        return { text: 'Working', color: 'brand' };
    }
    if (status === 'terminated') {
        return { text: 'Ended', color: 'informative' };
    }
    switch (reason?.type) {
        case undefined:
            return { text: 'Not started', color: 'informative' };
        case 'end_turn':
            return { text: 'Idle', color: 'success' };
        case 'requires_action':
            return { text: 'Waits for you', color: 'warning' };
        case 'retries_exhausted':
            return { text: 'Failed', color: 'danger' };
        case 'budget_reached':
            return { text: 'Budget used up', color: 'danger' };
        case 'refusal':
            return { text: 'Declined', color: 'danger' };
    }
}

/** One line about a tool call's input. */
export function callSummary(call: Pick<Call, 'input'>): string {
    const telling = TELLING.map((name) => field(call.input, name)).find((value) => value !== undefined);
    const text = telling ?? JSON.stringify(call.input) ?? '';
    const line = text.replace(/\s+/g, ' ').trim();
    if (line === '{}') {
        return '';
    }
    return line.length > MAX_SUMMARY ? `${line.slice(0, MAX_SUMMARY)}…` : line;
}

export function callTitle(call: Pick<Call, 'name' | 'server'>): string {
    return call.server === undefined ? call.name : `${call.server}: ${call.name}`;
}

export function sizeText(text: string): string {
    return formatBytes(new TextEncoder().encode(text).length);
}
