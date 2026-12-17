import { expect, test } from 'vitest';
import { compareLines, diffParts } from './diff.ts';

const numbers = (from: number, to: number) => Array.from({ length: to - from + 1 }, (_, index) => `${from + index}`);

test('says what happened to every line', () => {
    expect(compareLines('a\nb\nc', 'a\nB\nc\nd')).toEqual([
        { kind: 'same', text: 'a' },
        { kind: 'removed', text: 'b' },
        { kind: 'added', text: 'B' },
        { kind: 'same', text: 'c' },
        { kind: 'added', text: 'd' },
    ]);
});

test('equal texts have no parts, also when only the last line end differs', () => {
    expect(diffParts('a\nb', 'a\nb')).toEqual([]);
    expect(diffParts('a\nb', 'a\nb\n')).toEqual([]);
});

test('long unchanged stretches are counted, not shown', () => {
    const before = numbers(1, 30).join('\n');
    const after = before.replace('15', 'fifteen');
    const parts = diffParts(before, after);
    expect(parts.map((part) => (part.kind === 'skipped' ? part.count : part.lines.length))).toEqual([11, 8, 12]);
});

test('an empty text becomes lines', () => {
    expect(compareLines('', 'a')).toEqual([{ kind: 'added', text: 'a' }]);
});
