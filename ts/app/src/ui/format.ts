import type { Usage } from '@this/switchboard-api/types.ts';

const LOCALE = 'en-GB';
const moment = new Intl.DateTimeFormat(LOCALE, { dateStyle: 'medium', timeStyle: 'medium' });
const day = new Intl.DateTimeFormat(LOCALE, { dateStyle: 'medium' });
const relative = new Intl.RelativeTimeFormat(LOCALE, { numeric: 'auto' });
const whole = new Intl.NumberFormat(LOCALE);
/** Small amounts keep the digits that make them comparable. */
const smallUsd = new Intl.NumberFormat('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 4 });
const compact = new Intl.NumberFormat('en-US', { notation: 'compact', maximumFractionDigits: 1 });

const MINUTE = 60;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

export function formatMoment(time: string): string {
    return moment.format(new Date(time));
}

/** "5 minutes ago"; after a week the date says more. */
export function formatAge(time: string, now = Date.now()): string {
    const seconds = Math.round((new Date(time).getTime() - now) / 1000);
    const age = Math.abs(seconds);
    if (age < MINUTE) {
        return 'just now';
    }
    if (age < HOUR) {
        return relative.format(Math.trunc(seconds / MINUTE), 'minute');
    }
    if (age < DAY) {
        return relative.format(Math.trunc(seconds / HOUR), 'hour');
    }
    if (age < 7 * DAY) {
        return relative.format(Math.trunc(seconds / DAY), 'day');
    }
    return day.format(new Date(time));
}

export function formatDuration(milliseconds: number): string {
    const seconds = Math.max(milliseconds, 0) / 1000;
    if (seconds < 1) {
        return `${Math.round(seconds * 1000)} ms`;
    }
    if (seconds < MINUTE) {
        return `${seconds.toFixed(1)} s`;
    }
    if (seconds < HOUR) {
        return `${Math.floor(seconds / MINUTE)} min ${Math.floor(seconds % MINUTE)} s`;
    }
    return `${Math.floor(seconds / HOUR)} h ${Math.floor((seconds % HOUR) / MINUTE)} min`;
}

export function formatUsd(amount: number): string {
    if (amount === 0) {
        return '$0';
    }
    if (amount < 0.0001) {
        return '<$0.0001';
    }
    return `$${amount < 1 ? smallUsd.format(amount) : amount.toFixed(2)}`;
}

export function formatCount(count: number): string {
    return whole.format(count);
}

export function formatCompact(count: number): string {
    return compact.format(count);
}

export function formatBytes(bytes: number): string {
    if (bytes < 1024) {
        return `${bytes} bytes`;
    }
    if (bytes < 1024 * 1024) {
        return `${(bytes / 1024).toFixed(1)} kB`;
    }
    return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

export function inputTokens(usage: Usage): number {
    return usage.input_tokens + usage.cache_read_input_tokens + usage.cache_creation_input_tokens;
}
