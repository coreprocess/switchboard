import { expect, test } from 'vitest';
import { countText, rhythmText, statusLook } from './words.ts';

test('a state says what holds the agent up', () => {
    expect(statusLook({ status: 'working', is_stopped: false }).text).toBe('Working');
    expect(statusLook({ status: 'sleeping', is_stopped: false }).text).toBe('Sleeping');
    expect(statusLook({ status: 'sleeping', is_stopped: true }).text).toBe('Stopped');
    const blocked = { kind: 'budget_reached', reason: 'The budget of 5 dollars is used up.' } as const;
    expect(statusLook({ status: 'blocked', blocked, is_stopped: false }).text).toBe('Blocked: the budget is used up');
});

test('rhythms are told in the largest unit that fits', () => {
    const told = [1, 45, 60, 120, 1440].map((minutes) => rhythmText({ type: 'every', minutes }));
    expect(told).toEqual(['every minute', 'every 45 minutes', 'every hour', 'every 2 hours', 'every day']);
    const cron = (expression: string) => rhythmText({ type: 'cron', expression, timezone: 'Europe/Berlin' });
    expect(cron('0 7 * * 1')).toBe('every Monday at 07:00 (Europe/Berlin)');
    expect(cron('0 7 * 3 1')).toBe('0 7 * 3 1 (Europe/Berlin)');
    expect([countText(1, 'loop'), countText(2, 'loop')]).toEqual(['1 loop', '2 loops']);
});
