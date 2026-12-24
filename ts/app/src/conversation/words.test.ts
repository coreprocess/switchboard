import type { Sender } from '@this/switchboard-api/types.ts';
import { expect, test } from 'vitest';
import { artifactNote, callSummary, callTitle, problemLook, senderName, senderWay } from './words.ts';

const person = { id: '00000000-0000-0000-0000-000000000000', name: 'Ada' };

test('every message says who wrote it and on which way', () => {
    const senders: Sender[] = [
        { type: 'person', person },
        { type: 'mcp_client', person },
        { type: 'agent', agent_id: 'agent_1', name: 'Reviewer' },
        { type: 'loop', loop_id: 'loop_1' },
        { type: 'integration', person, place: 'ops', header: '[teams]' },
        { type: 'switchboard', notice: 'subagent-done' },
    ];
    const told = senders.map((sender) => [senderName(sender), senderWay(sender)].filter(Boolean).join(', '));
    expect(told).toEqual([
        'Ada',
        'Ada, over MCP',
        'Reviewer, agent',
        'Loop, the agent reminds itself',
        'Ada, ops',
        'Switchboard',
    ]);
});

test('what the agent works around by itself is no error', () => {
    expect(problemLook({ problem: 'sandbox_failed', isRetrying: false })).toEqual({
        title: 'The sandbox failed.',
        intent: 'error',
    });
    expect(problemLook({ problem: 'model_overloaded', isRetrying: true })).toEqual({
        title: 'The model is overloaded; trying again.',
        intent: 'warning',
    });
    expect(problemLook({ problem: 'memory_conflict', isRetrying: false }).intent).toBe('warning');
});

test('a call is told in one line', () => {
    expect(callSummary({ input: { command: 'ls\n  -la', timeout: 5 } })).toBe('ls -la');
    expect(callSummary({ input: { limit: 5 } })).toBe('{"limit":5}');
    expect(callSummary({ input: {} })).toBe('');
    expect(callSummary({ input: { query: 'x'.repeat(200) } })).toHaveLength(141);
    expect(callTitle({ name: 'query', server: 'logs' })).toBe('logs: query');
});

test('a message says whether the agent got the artifacts in it', () => {
    const details = {
        right: 'edit' as const,
        title: 'Report',
        address: 'https://lighttable.example.com/a/art_1',
        version: 1,
        file_count: 0,
        bytes: 0,
        files: [],
        open_to: [],
    };
    expect(artifactNote({ id: 'art_1', outcome: 'given', details })).toBe('The agent may read and edit it.');
    const refused = artifactNote({ id: 'art_1', outcome: 'no_access' });
    expect(refused).toBe('The agent did not get this artifact: whoever wrote the message cannot open it.');
});
