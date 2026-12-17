import { expect, test } from 'vitest';
import { buildTree } from './fileTree.ts';

test('paths become folders and files, folders first', () => {
    expect(buildTree(['state.md', 'a/z.md', 'a/b/c.md', 'a/b.md'])).toEqual([
        {
            name: 'a',
            path: 'a',
            children: [
                { name: 'b', path: 'a/b', children: [{ name: 'c.md', path: 'a/b/c.md' }] },
                { name: 'b.md', path: 'a/b.md' },
                { name: 'z.md', path: 'a/z.md' },
            ],
        },
        { name: 'state.md', path: 'state.md' },
    ]);
});
