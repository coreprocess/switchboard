import { expect, test } from 'vitest';
import { chosenSpace, withSpace } from './chosenSpace.ts';

test('a location brings a workspace only when someone chose one', () => {
    expect(chosenSpace(withSpace('space_1'))).toBe('space_1');
    expect([null, undefined, 'space_1', {}, { space: 1 }].map(chosenSpace)).toEqual(Array(5).fill(undefined));
});
