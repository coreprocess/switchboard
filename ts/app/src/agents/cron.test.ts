import { expect, test } from 'vitest';
import { cronText } from './cron.ts';

test.each([
    ['0 9 * * *', 'every day at 09:00'],
    ['0 9 * * 1-5', 'weekdays at 09:00'],
    ['30 10 * * 0,6', 'weekends at 10:30'],
    ['30 10 * * 6-7', 'weekends at 10:30'],
    ['0 7 * * 1', 'every Monday at 07:00'],
    ['5 7,19 * * 1,3,5', 'every Monday, Wednesday and Friday at 07:05 and 19:05'],
    ['0 6 1 * *', 'on day 1 of every month at 06:00'],
    ['0 * * * *', 'every hour'],
    ['7 * * * *', 'every hour, 7 minutes past'],
    ['*/15 * * * *', 'every 15 minutes'],
    ['0 */2 * * *', 'every 2 hours'],
])('%s is told in words', (expression, words) => {
    expect(cronText(expression)).toBe(words);
});

test.each([
    '*/7 * * * *',
    '0 */5 * * *',
    '0 9 1 * 1',
    '0 9 * 3 *',
    '0 9 * * MON#1',
    '0,30 9 * * *',
    '0 25 * * *',
    '*/15 * * * 1-5',
    '0 9 * *',
])('%s has no words', (expression) => {
    expect(cronText(expression)).toBeUndefined();
});
