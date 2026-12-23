// What states and rhythms are called in front of people.

import type { Agent, BlockKind, Rhythm } from '@this/switchboard-api/types.ts';
import { cronText } from './cron.ts';

const BLOCKED: Record<BlockKind, string> = {
    budget_reached: 'The budget is used up',
    model_missing: 'The model is missing',
    models_unknown: 'The models are not known',
    model_failed: 'The model failed',
    refused: 'The model declined',
    setup_invalid: 'The setup cannot be used',
    internal: 'Internal error',
};

type Look = { text: string; color: 'brand' | 'warning' | 'danger' | 'informative' };

export function statusLook({ status, blocked, is_stopped }: Pick<Agent, 'status' | 'blocked' | 'is_stopped'>): Look {
    switch (status) {
        case 'working':
            return { text: 'Working', color: 'brand' };
        case 'sleeping':
            return is_stopped ? { text: 'Stopped', color: 'warning' } : { text: 'Sleeping', color: 'informative' };
        case 'blocked':
            return { text: blocked ? `Blocked: ${BLOCKED[blocked.kind].toLowerCase()}` : 'Blocked', color: 'danger' };
    }
}

const HOUR = 60;
const DAY = 24 * HOUR;

/** “every 2 hours”, “weekdays at 09:00 (Europe/Berlin)”. */
export function rhythmText(rhythm: Rhythm): string {
    if (rhythm.type === 'cron') {
        return `${cronText(rhythm.expression) ?? rhythm.expression} (${rhythm.timezone})`;
    }
    const { minutes } = rhythm;
    if (minutes % DAY === 0) {
        return every(minutes / DAY, 'day');
    }
    return minutes % HOUR === 0 ? every(minutes / HOUR, 'hour') : every(minutes, 'minute');
}

function every(count: number, unit: string): string {
    return count === 1 ? `every ${unit}` : `every ${count} ${unit}s`;
}

/** “1 loop”, “3 loops”. */
export function countText(count: number, one: string): string {
    return `${count} ${one}${count === 1 ? '' : 's'}`;
}
