import { expect, test } from 'vitest';
import { newHosts } from './hosts.ts';

test('a host is new when no known one covers it, as the server has it', () => {
    const known = ['api.example.com', '*.example.org'];
    const covered = ['API.example.com', '*.example.org', 'a.example.org', '*.b.example.org'];
    expect(newHosts(covered, known)).toEqual([]);
    const added = ['example.org', '*.example.com', 'other.example.com', 'badexample.org'];
    expect(newHosts([...covered, ...added], known)).toEqual(added);
});
