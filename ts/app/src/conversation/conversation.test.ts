import type { AgentEvent, Sender, Usage } from '@this/switchboard-api/types.ts';
import { expect, test } from 'vitest';
import { applyEvents, applyText, dropPreview, EMPTY, type Entry, waitingCalls } from './conversation.ts';

const START = Date.parse('2026-01-01T10:00:00Z');
const ADA: Sender = { type: 'person', person: { id: '00000000-0000-0000-0000-000000000000', name: 'Ada' } };
const USAGE: Usage = {
    input_tokens: 10,
    cache_read_input_tokens: 0,
    cache_creation_input_tokens: 0,
    output_tokens: 5,
    list_cost_usd: 0.5,
};

type Body<Event> = Event extends AgentEvent ? Omit<Event, 'agent_id' | 'seq' | 'created_at' | 'id'> : never;
type Happening = Body<AgentEvent> & { id?: string };

/** One event each second, unless it says another time. */
function log(...bodies: (Happening | [number, Happening])[]): AgentEvent[] {
    return bodies.map((entry, index) => {
        const [second, body] = Array.isArray(entry) ? entry : [index, entry];
        const created_at = new Date(START + second * 1000).toISOString();
        return { id: `evt_${index + 1}`, agent_id: 'agent_1', seq: index + 1, created_at, ...body };
    });
}

const message = (text: string): Happening => ({ type: 'message.received', from: ADA, text, files: [] });
const working: Happening = { type: 'state.working' };
const asleep: Happening = { type: 'state.sleeping', stopped: false };
const request = (duration_ms = 500): Happening => ({ type: 'model.request', model: 'sol', usage: USAGE, duration_ms });
const call = (id: string, needs_approval = false): Happening => ({
    id,
    type: 'call.started',
    name: 'query',
    mcp_server: 'logs',
    input: { text: 'error' },
    needs_approval,
});
const finished = (call_id: string, is_error = false): Happening => ({
    type: 'call.finished',
    call_id,
    content: [{ type: 'text', text: 'rows' }],
    is_error,
});
const kinds = (entries: readonly Entry[]) => entries.map(({ kind }) => kind);

test('a turn is told in the order things happened, with what it took', () => {
    const told = applyEvents(
        EMPTY,
        log(
            message('Look'),
            working,
            { type: 'agent.text', text: 'Looking' },
            call('c1'),
            request(2000),
            finished('c1'),
            asleep
        )
    );
    expect(kinds(told.entries)).toEqual(['message', 'text', 'call', 'request', 'rest']);
    expect(told.entries.at(-1)).toMatchObject({ isStopped: false, turn: { requests: 1, costUsd: 0.5 } });
    expect(told.calls.get('c1')).toMatchObject({ state: 'done', server: 'logs', isLate: false });
    expect(told.state?.status).toBe('sleeping');
    expect(told.openCalls).toEqual([]);
});

test('events that are known already change nothing', () => {
    const events = log(message('Look'), working);
    const once = applyEvents(EMPTY, events);
    expect(applyEvents(once, events).entries).toHaveLength(1);
    expect(EMPTY.entries).toHaveLength(0);
});

test('a message counts as read once a request began after it', () => {
    const events = log(message('First'), working, [4, message('Second')], [5, request(3000)]);
    const midway = applyEvents(EMPTY, events);
    // the request began at second 2: only the first message was in it
    expect([...midway.unread]).toEqual(['evt_3']);
    const later = applyEvents(midway, [
        ...events,
        ...log(request(100)).map((event) => ({ ...event, seq: 5, created_at: at(8) })),
    ]);
    expect(later.unread.size).toBe(0);
    const old = log(message('Old')).map((event) => ({ ...event, read_at: at(1) }));
    expect(applyEvents(EMPTY, old).unread.size).toBe(0);
});

test('a call waits for a person, who allows it', () => {
    const waiting = applyEvents(EMPTY, log(working, call('c1', true)));
    expect(waitingCalls(waiting).map(({ id }) => id)).toEqual(['c1']);
    const by = { id: 'person_1', name: 'Bo' };
    const events = log(working, call('c1', true), [9, { type: 'call.decided', call_id: 'c1', allowed: true, by }]);
    const allowed = applyEvents(EMPTY, events);
    expect(waitingCalls(allowed)).toEqual([]);
    expect(allowed.calls.get('c1')).toMatchObject({ state: 'running', startedAt: at(9), decision: { by: 'Bo' } });
});

test('a call that runs can turn out to need a person', () => {
    const events = log(working, call('c1'), { type: 'call.approval_needed', call_id: 'c1' });
    expect(waitingCalls(applyEvents(EMPTY, events)).map(({ id }) => id)).toEqual(['c1']);
});

test('a refused call stays refused when its result arrives', () => {
    const by = { id: 'person_1', name: 'Bo' };
    const refused = applyEvents(
        EMPTY,
        log(
            working,
            call('c1', true),
            { type: 'call.decided', call_id: 'c1', allowed: false, by, note: 'Not today' },
            finished('c1', true)
        )
    );
    expect(refused.calls.get('c1')).toMatchObject({ state: 'refused', decision: { by: 'Bo', note: 'Not today' } });
    expect(kinds(refused.entries)).toEqual(['call']);
});

test('what comes back after the agent went on has its own place', () => {
    const wentOn = applyEvents(EMPTY, log(working, call('c1'), [10, request(1000)], asleep, [20, finished('c1')]));
    expect(kinds(wentOn.entries)).toEqual(['call', 'request', 'rest', 'lateResult']);
    expect(wentOn.calls.get('c1')?.isLate).toBe(true);
    // the request that asked for the call began before it
    const inTime = applyEvents(EMPTY, log(working, [2, call('c1')], [3, request(2000)], [4, finished('c1')]));
    expect(inTime.calls.get('c1')?.isLate).toBe(false);
});

test('a card stands where it was changed last, and takes one click until it changes again', () => {
    const card = (content: string, version: number): Happening => ({
        type: 'agent.card',
        card_id: 'card_1',
        content,
        version,
    });
    const click: Happening = {
        type: 'message.received',
        from: ADA,
        text: '',
        files: [],
        card: { card_id: 'card_1', data: { do: 'go' } },
    };
    const clicked = applyEvents(EMPTY, log(card('one', 1), click));
    expect(clicked.cards.get('card_1')).toEqual({
        content: 'one',
        version: 1,
        changedBy: 'evt_1',
        answer: { by: 'Ada', data: { do: 'go' } },
    });
    const changed = applyEvents(EMPTY, log(card('one', 1), click, card('two', 2)));
    expect(changed.cards.get('card_1')).toEqual({ content: 'two', version: 2, changedBy: 'evt_3' });
    expect(kinds(changed.entries)).toEqual(['card', 'message', 'card']);
});

test('text shows while it is written, until the whole text is there', () => {
    const writing = applyText(applyText(applyEvents(EMPTY, log(working)), { text: 'Hel' }), { text: 'lo' });
    expect(writing.preview).toBe('Hello');
    const complete = applyEvents(writing, log(working, { type: 'agent.text', text: 'Hello' }));
    expect(complete.preview).toBe('');
    expect(applyText(complete, { text: 'llo' }).preview).toBe('');
    expect(dropPreview(writing).preview).toBe('');
});

test('a block says why, and nothing is written any more', () => {
    const block = { kind: 'budget_reached', reason: 'The budget is used up.' } as const;
    const blocked = applyEvents(applyText(EMPTY, { text: 'Hel' }), log(working, { type: 'state.blocked', block }));
    expect(blocked.state).toMatchObject({ status: 'blocked', blocked: block });
    expect(blocked.preview).toBe('');
    expect(blocked.entries.at(-1)).toMatchObject({ kind: 'blocked', block });
});

function at(second: number): string {
    return new Date(START + second * 1000).toISOString();
}
