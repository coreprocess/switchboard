import type { SessionEvent, Usage } from '@this/switchboard-api/types.ts';
import { expect, test } from 'vitest';
import { applyEvents, applyText, type Conversation, dropPreviews, EMPTY, MAIN, waitingCalls } from './conversation.ts';

type Body = SessionEvent extends infer Event
    ? Event extends SessionEvent
        ? Omit<Event, 'id' | 'seq' | 'created_at'> & { id?: string }
        : never
    : never;

/** A log with growing numbers, one second between two events. */
function log(...bodies: Body[]): SessionEvent[] {
    return bodies.map((body, index) => ({
        id: `sevt_${index + 1}`,
        seq: index + 1,
        created_at: new Date(Date.UTC(2026, 0, 1, 0, 0, index)).toISOString(),
        ...body,
    }));
}

const text = (value: string) => [{ type: 'text' as const, text: value }];
const running: Body = { type: 'session.status_running' };
const endTurn: Body = { type: 'session.status_idle', stop_reason: { type: 'end_turn' } };
const usage = (list_cost_usd: number): Usage => ({
    input_tokens: 10,
    cache_read_input_tokens: 0,
    cache_creation_input_tokens: 0,
    output_tokens: 5,
    list_cost_usd,
});
const request = (cost: number): Body => ({
    type: 'span.model_request_end',
    model: 'm',
    usage: usage(cost),
    duration_ms: 5,
});

const thread = (conversation: Conversation, id = MAIN) => conversation.threads.get(id);
const kinds = (conversation: Conversation, id = MAIN) => thread(conversation, id)?.entries.map((entry) => entry.kind);

test('a turn from the question to the answer', () => {
    const conversation = applyEvents(
        EMPTY,
        log(
            { type: 'user.message', content: text('Hi') },
            running,
            request(0.25),
            { type: 'agent.thinking', summary: 'Hm' },
            { type: 'agent.thinking' },
            { type: 'agent.message', content: text('Hello') },
            request(0.5),
            endTurn
        )
    );
    expect(kinds(conversation)).toEqual(['user', 'request', 'thinking', 'message', 'request', 'stop']);
    expect(conversation.status).toBe('idle');
    expect(thread(conversation)?.entries.at(-1)).toMatchObject({
        reason: { type: 'end_turn' },
        turn: { startedAt: '2026-01-01T00:00:01.000Z', requests: 2, costUsd: 0.75 },
    });
});

test('pages and repeated events give the same conversation as the whole log at once', () => {
    const events = log(
        { type: 'user.message', content: text('Hi') },
        running,
        { type: 'agent.tool_use', id: 'call', name: 'bash', input: { command: 'ls' }, requires_confirmation: false },
        { type: 'agent.tool_result', tool_use_id: 'call', content: text('a.txt'), is_error: false },
        { type: 'agent.message', content: text('Done') },
        endTurn
    );
    const whole = applyEvents(EMPTY, events);
    const paged = [events.slice(0, 3), events.slice(1, 5), events.slice(4)].reduce(applyEvents, EMPTY);
    expect(paged).toEqual(whole);
});

test('what did not change stays the same object', () => {
    const events = log(
        running,
        { type: 'session.thread_created', session_thread_id: 'sub', agent_name: 'helper', tool_use_id: 'x' },
        { type: 'agent.message', content: text('Hi') }
    );
    const before = applyEvents(EMPTY, events.slice(0, 2));
    const after = applyEvents(before, events.slice(2));
    expect(after.threads.get('sub')).toBe(before.threads.get('sub'));
    expect(thread(before)?.entries).toEqual([]);
});

test('results are joined with their calls', () => {
    const conversation = applyEvents(
        EMPTY,
        log(
            running,
            { type: 'agent.tool_use', id: 'a', name: 'bash', input: {}, requires_confirmation: false },
            {
                type: 'agent.mcp_tool_use',
                id: 'b',
                mcp_server_name: 'logs',
                name: 'query',
                input: {},
                requires_confirmation: false,
            },
            { type: 'agent.mcp_tool_result', mcp_tool_use_id: 'b', content: text('no'), is_error: true },
            { type: 'agent.tool_result', tool_use_id: 'a', content: text('yes'), is_error: false }
        )
    );
    expect(kinds(conversation)).toEqual(['call', 'call']);
    expect(conversation.calls.get('a')).toMatchObject({ state: 'done', endedAt: '2026-01-01T00:00:04.000Z' });
    expect(conversation.calls.get('b')).toMatchObject({ state: 'failed', server: 'logs', result: text('no') });
    expect(conversation.openCalls).toEqual([]);
});

test('calls wait for a person, and their time begins when the person allowed them', () => {
    const asks = (id: string): Body => ({
        type: 'agent.tool_use',
        id,
        name: 'bash',
        input: {},
        requires_confirmation: true,
    });
    const events = log(
        running,
        asks('a'),
        asks('b'),
        { type: 'session.status_idle', stop_reason: { type: 'requires_action', event_ids: ['a', 'b'] } },
        { type: 'user.message', content: text('Hurry') },
        { type: 'user.tool_confirmation', tool_use_id: 'a', result: 'allow' },
        { type: 'user.tool_confirmation', tool_use_id: 'b', result: 'deny', deny_message: 'too risky' },
        running,
        { type: 'agent.tool_result', tool_use_id: 'a', content: [], is_error: false },
        endTurn,
        running
    );
    const waiting = applyEvents(EMPTY, events.slice(0, 5));
    expect(waitingCalls(waiting).map((call) => call.id)).toEqual(['a', 'b']);
    expect(waiting.stopReason?.type).toBe('requires_action');

    const resumed = applyEvents(waiting, events.slice(5, 9));
    expect(waitingCalls(resumed)).toEqual([]);
    expect(resumed.calls.get('a')).toMatchObject({ state: 'done', startedAt: '2026-01-01T00:00:05.000Z' });
    expect(resumed.calls.get('b')).toMatchObject({ state: 'denied', denyMessage: 'too risky' });
    // the message still waits: the turn goes on
    expect(resumed.queued).toHaveLength(1);
    expect(applyEvents(resumed, events.slice(9)).queued).toEqual([]);
});

test('a message sent while the agent works stands where the agent read it', () => {
    const events = log(
        { type: 'user.message', content: text('First') },
        running,
        { type: 'user.message', content: text('Second') },
        { type: 'agent.message', content: text('Answer to the first') },
        endTurn,
        running
    );
    expect(applyEvents(EMPTY, events.slice(0, 4)).queued).toMatchObject([{ content: text('Second') }]);
    const after = applyEvents(EMPTY, events);
    expect(after.queued).toEqual([]);
    expect(kinds(after)).toEqual(['user', 'message', 'stop', 'user']);
});

test('what an interrupt left open waits for nobody', () => {
    const conversation = applyEvents(
        EMPTY,
        log(
            running,
            { type: 'agent.custom_tool_use', id: 'card', name: 'show_card', input: {} },
            { type: 'session.status_idle', stop_reason: { type: 'requires_action', event_ids: ['card'] } },
            { type: 'user.interrupt' },
            running,
            endTurn
        )
    );
    expect(waitingCalls(conversation)).toEqual([]);
    expect(conversation.calls.get('card')?.state).toBe('dropped');
    expect(thread(conversation)?.entries.at(-1)).toMatchObject({ turn: { isInterrupted: true } });
});

test('subagents have threads of their own', () => {
    const start: Body = {
        type: 'agent.tool_use',
        id: 'start',
        name: 'start_subagent',
        input: { agent: 'helper', prompt: 'Count the files' },
        requires_confirmation: false,
    };
    const again: Body = {
        type: 'agent.tool_use',
        id: 'again',
        name: 'message_subagent',
        input: { subagent_id: 'sub', prompt: 'And the folders' },
        requires_confirmation: false,
    };
    const answer = (id: string): Body => ({
        type: 'agent.tool_result',
        tool_use_id: id,
        content: text('3'),
        is_error: false,
    });
    const events = log(
        running,
        start,
        { type: 'session.thread_created', session_thread_id: 'sub', agent_name: 'helper', tool_use_id: 'start' },
        { type: 'agent.message', session_thread_id: 'sub', content: text('3') },
        answer('start'),
        again,
        { type: 'agent.message', session_thread_id: 'sub', content: text('1') },
        answer('again')
    );
    const working = applyEvents(EMPTY, events.slice(0, 4));
    expect(thread(working, 'sub')).toMatchObject({ agentName: 'helper', isWorking: true });
    expect(working.calls.get('start')?.subagent).toBe('sub');
    expect(thread(applyEvents(EMPTY, events.slice(0, 5)), 'sub')?.isWorking).toBe(false);
    expect(thread(applyEvents(EMPTY, events.slice(0, 6)), 'sub')?.isWorking).toBe(true);

    const all = applyEvents(EMPTY, events);
    expect(kinds(all)).toEqual(['call', 'call']);
    expect(thread(all, 'sub')?.entries).toMatchObject([
        { kind: 'prompt', text: 'Count the files' },
        { kind: 'message' },
        { kind: 'prompt', text: 'And the folders' },
        { kind: 'message' },
    ]);
    expect(thread(all, 'sub')?.isWorking).toBe(false);
});

test('a preview lasts until the complete message of its thread', () => {
    const events = log(
        running,
        { type: 'session.thread_created', session_thread_id: 'sub', agent_name: 'helper', tool_use_id: 'x' },
        { type: 'agent.message', content: text('Hello there') }
    );
    let conversation = applyEvents(EMPTY, events.slice(0, 2));
    conversation = applyText(conversation, { text: 'Hello ' });
    conversation = applyText(conversation, { text: 'th' });
    conversation = applyText(conversation, { session_thread_id: 'sub', text: 'Counting' });
    expect(thread(conversation)?.preview).toBe('Hello th');

    conversation = applyEvents(conversation, events.slice(2));
    expect(thread(conversation)?.preview).toBe('');
    expect(thread(conversation, 'sub')?.preview).toBe('Counting');

    // the rest of a preview may arrive after its message
    expect(thread(applyText(conversation, { text: 'ere' }))?.preview).toBe('');
    expect(thread(applyText(conversation, { text: 'Next' }))?.preview).toBe('Next');
    expect(thread(dropPreviews(conversation), 'sub')?.preview).toBe('');
});

test('a failed attempt takes its preview with it', () => {
    const events = log(running, {
        type: 'session.error',
        error: { kind: 'model_overloaded', message: 'the model is overloaded', retrying: true },
    });
    const writing = applyText(applyEvents(EMPTY, events.slice(0, 1)), { text: 'Hal' });
    const failed = applyEvents(writing, events.slice(1));
    expect(thread(failed)?.preview).toBe('');
    expect(kinds(failed)).toEqual(['error']);
});

test('thousands of events are put together quickly', () => {
    const bodies = Array.from({ length: 5000 }, (_, index): Body[] => [
        { type: 'agent.tool_use', id: `c${index}`, name: 'bash', input: {}, requires_confirmation: false },
        { type: 'agent.tool_result', tool_use_id: `c${index}`, content: text('x'), is_error: false },
    ]).flat();
    const events = log(running, ...bodies);
    const start = performance.now();
    const conversation = applyEvents(EMPTY, events);
    expect(conversation.calls.size).toBe(5000);
    expect(performance.now() - start).toBeLessThan(1000);
});
