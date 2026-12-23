import { expect, test } from 'vitest';
import { affectedText, savingText } from './words.ts';

test('names who works with something', () => {
    expect(affectedText({ agents: 0, professions: [] })).toBeUndefined();
    expect(affectedText({ agents: 1, professions: [] })).toBe('1 agent works with it now.');
    expect(affectedText({ agents: 0, professions: ['ops'] })).toBe('the profession “ops” works with it now.');
    expect(affectedText({ agents: 3, professions: ['a', 'b', 'c'] })).toBe(
        '3 agents and the professions “a”, “b” and “c” work with it now.'
    );
});

test('only a change that agents feel needs a warning', () => {
    expect(savingText({ agents: 0, professions: ['ops'] })).toBeUndefined();
    expect(savingText({ agents: 2, professions: [] })).toContain('2 agents');
});
