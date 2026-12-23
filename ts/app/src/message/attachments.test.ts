import { expect, test } from 'vitest';
import { fileProblem } from './attachments.ts';

test('files that the server would refuse are named at once', () => {
    expect(fileProblem({ name: 'a.txt', size: 1 })).toBeUndefined();
    expect(fileProblem({ name: 'a.txt', size: 0 })).toBe('a.txt is empty.');
    expect(fileProblem({ name: 'a.zip', size: 31 * 1024 * 1024 })).toBe('a.zip is larger than 30.0 MB.');
});
