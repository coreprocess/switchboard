// A session's log as a conversation: what people read is put together from events that arrive one by one.
//
// Every thread (the session's agent, and one per subagent) has entries in the order things happened. A tool call is
// one entry; its confirmation and its result are joined to it later. Nothing here is changed in place: applying
// events returns a new conversation that shares everything that stayed the same, so React can skip it.

import type {
    ContentBlock,
    SessionError,
    SessionEvent,
    SessionStatus,
    StopReason,
    TextPreview,
    Usage,
} from '@this/switchboard-api/types.ts';

/** The key of the session's own thread; subagents' threads have IDs. */
export const MAIN = 'main';

/** A message of a person, or of the integration that speaks for people; `sentBy` names who wrote it here. */
export type UserEntry = { kind: 'user'; id: string; at: string; content: ContentBlock[]; sentBy?: string };

export type Entry =
    | UserEntry
    /** What another agent told this thread's agent. */
    | { kind: 'prompt'; id: string; at: string; text: string }
    | { kind: 'message'; id: string; at: string; content: ContentBlock[] }
    /** A file the agent offers for download. */
    | { kind: 'file'; id: string; at: string; fileId: string; name: string }
    | { kind: 'thinking'; id: string; at: string; summary: string }
    | { kind: 'call'; id: string; at: string }
    | { kind: 'request'; id: string; at: string; model: string; usage: Usage; durationMs: number }
    | { kind: 'error'; id: string; at: string; error: SessionError }
    | { kind: 'compaction'; id: string; at: string }
    | { kind: 'stop'; id: string; at: string; reason: StopReason; turn: Turn }
    | { kind: 'ended'; id: string; at: string };

/** What one turn took, from the first request to its end, and whether a person stopped it. */
export type Turn = { startedAt: string; requests: number; costUsd: number; isInterrupted: boolean };

export type CallState = 'running' | 'needs_confirmation' | 'needs_result' | 'done' | 'failed' | 'denied' | 'dropped';

export type Call = {
    id: string;
    kind: 'tool' | 'mcp' | 'custom';
    name: string;
    server?: string;
    input: unknown;
    thread: string;
    state: CallState;
    /** When it began to run: after a person allowed it, if it had to wait for one. */
    startedAt: string;
    endedAt?: string;
    result: ContentBlock[];
    /** What the person said who did not allow it. */
    denyMessage?: string;
    /** The thread of the subagent it started or wrote to. */
    subagent?: string;
};

export type Thread = {
    id: string;
    agentName: string;
    isWorking: boolean;
    entries: Entry[];
    /** Text the model is writing at this moment. */
    preview: string;
    /** The text of its latest answer: previews that arrive late repeat its end. */
    lastAnswer: string;
};

export type Conversation = {
    lastSeq: number;
    status: SessionStatus;
    stopReason?: StopReason;
    threads: ReadonlyMap<string, Thread>;
    calls: ReadonlyMap<string, Call>;
    /** Calls without an end, oldest first. */
    openCalls: readonly string[];
    /** Messages the session has not read yet. */
    queued: readonly UserEntry[];
    turn: Turn;
};

const NO_TURN: Turn = { startedAt: '', requests: 0, costUsd: 0, isInterrupted: false };

function newThread(id: string, agentName: string, isWorking: boolean): Thread {
    return { id, agentName, isWorking, entries: [], preview: '', lastAnswer: '' };
}

export const EMPTY: Conversation = {
    lastSeq: 0,
    status: 'idle',
    threads: new Map([[MAIN, newThread(MAIN, '', false)]]),
    calls: new Map(),
    openCalls: [],
    queued: [],
    turn: NO_TURN,
};

/** The calls that wait for a person or an integration. */
export function waitingCalls(conversation: Conversation): Call[] {
    return conversation.openCalls.flatMap((id) => {
        const call = conversation.calls.get(id);
        const isWaiting = call?.state === 'needs_confirmation' || call?.state === 'needs_result';
        return isWaiting ? [call] : [];
    });
}

export function textOf(content: ContentBlock[]): string {
    return content.flatMap((block) => (block.type === 'text' ? [block.text] : [])).join('\n\n');
}

/** Adds events in the order of the log; what is known already is left out. */
export function applyEvents(conversation: Conversation, events: SessionEvent[]): Conversation {
    const draft = new Draft(conversation);
    for (const event of events) {
        if (event.seq > draft.next.lastSeq) {
            draft.next.lastSeq = event.seq;
            draft.apply(event);
        }
    }
    return draft.next;
}

/** Adds text a model is writing. It stays until the complete message arrives as an event. */
export function applyText(conversation: Conversation, { session_thread_id, text }: TextPreview): Conversation {
    const id = session_thread_id ?? MAIN;
    const thread = conversation.threads.get(id);
    if (thread === undefined) {
        return conversation;
    }
    const preview = thread.preview + text;
    if (thread.lastAnswer.endsWith(preview)) {
        return conversation;
    }
    return { ...conversation, threads: new Map(conversation.threads).set(id, { ...thread, preview }) };
}

/** Forgets all previews: after a lost connection their beginning and their end no longer belong together. */
export function dropPreviews(conversation: Conversation): Conversation {
    const threads = [...conversation.threads].map(([id, thread]) => [id, { ...thread, preview: '' }] as const);
    return { ...conversation, threads: new Map(threads) };
}

type Mutable<T> = { -readonly [Key in keyof T]: T[Key] };

/** Applies a batch of events and copies each thing at most once for it. */
class Draft {
    readonly next: Mutable<Conversation>;
    readonly #threads: Map<string, Thread>;
    readonly #calls: Map<string, Call>;
    readonly #copied = new Set<string>();

    constructor(conversation: Conversation) {
        this.#threads = new Map(conversation.threads);
        this.#calls = new Map(conversation.calls);
        this.next = { ...conversation, threads: this.#threads, calls: this.#calls };
    }

    apply(event: SessionEvent) {
        const { id, created_at: at } = event;
        const thread = event.session_thread_id ?? MAIN;
        switch (event.type) {
            case 'user.message':
                // it becomes part of the conversation when a turn takes it
                this.next.queued = [
                    ...this.next.queued,
                    { kind: 'user', id, at, content: event.content, sentBy: event.sent_by?.name },
                ];
                return;
            case 'user.interrupt':
                this.next.turn = { ...this.next.turn, isInterrupted: true };
                return;
            case 'user.tool_confirmation':
                if (event.result === 'allow') {
                    this.#changeCall(event.tool_use_id, { state: 'running', startedAt: at });
                } else {
                    const denyMessage = event.deny_message ?? undefined;
                    this.#endCall(event.tool_use_id, { state: 'denied', endedAt: at, denyMessage });
                }
                return;
            case 'user.custom_tool_result':
                this.#finishCall(event.custom_tool_use_id, at, event.content ?? [], event.is_error ?? false);
                return;
            case 'agent.message': {
                this.#add(thread, { kind: 'message', id, at, content: event.content });
                const changed = this.#thread(thread);
                changed.preview = '';
                changed.lastAnswer += textOf(event.content);
                return;
            }
            case 'agent.thinking':
                if (event.summary) {
                    this.#add(thread, { kind: 'thinking', id, at, summary: event.summary });
                }
                return;
            case 'agent.tool_use': {
                const state = event.requires_confirmation ? 'needs_confirmation' : 'running';
                const { name, input } = event;
                this.#startCall({ id, kind: 'tool', name, input, thread, state, startedAt: at, result: [] });
                this.#continueSubagent(id, at, name, input);
                return;
            }
            case 'agent.mcp_tool_use': {
                const state = event.requires_confirmation ? 'needs_confirmation' : 'running';
                const { name, input, mcp_server_name: server } = event;
                this.#startCall({ id, kind: 'mcp', name, server, input, thread, state, startedAt: at, result: [] });
                return;
            }
            case 'agent.custom_tool_use': {
                const { name, input } = event;
                const state = 'needs_result';
                this.#startCall({ id, kind: 'custom', name, input, thread, state, startedAt: at, result: [] });
                return;
            }
            case 'agent.tool_result':
                this.#finishCall(event.tool_use_id, at, event.content, event.is_error);
                return;
            case 'agent.mcp_tool_result':
                this.#finishCall(event.mcp_tool_use_id, at, event.content, event.is_error);
                return;
            case 'agent.file':
                this.#add(thread, { kind: 'file', id, at, fileId: event.file_id, name: event.name });
                return;
            case 'agent.thread_context_compacted':
                this.#add(thread, { kind: 'compaction', id, at });
                return;
            case 'session.thread_created': {
                this.#threads.set(thread, newThread(thread, event.agent_name, true));
                this.#changeCall(event.tool_use_id, { subagent: thread });
                this.#addPrompt(thread, id, at, this.#calls.get(event.tool_use_id)?.input);
                return;
            }
            case 'session.status_running':
                this.#startTurn(at);
                return;
            case 'session.status_idle':
                this.next.status = 'idle';
                this.next.stopReason = event.stop_reason;
                this.#add(MAIN, { kind: 'stop', id, at, reason: event.stop_reason, turn: this.next.turn });
                if (event.stop_reason.type !== 'requires_action') {
                    this.#endTurn(at);
                }
                return;
            case 'session.status_terminated':
                this.next.status = 'terminated';
                this.next.stopReason = undefined;
                this.#endTurn(at);
                this.#add(MAIN, { kind: 'ended', id, at });
                return;
            case 'session.error':
                this.#add(thread, { kind: 'error', id, at, error: event.error });
                // another attempt begins its text anew
                this.#thread(thread).preview = '';
                return;
            case 'span.model_request_end': {
                const { model, usage, duration_ms: durationMs } = event;
                this.#add(thread, { kind: 'request', id, at, model, usage, durationMs });
                this.#thread(thread).lastAnswer = '';
                const { turn } = this.next;
                const costUsd = turn.costUsd + usage.list_cost_usd;
                this.next.turn = { ...turn, requests: turn.requests + 1, costUsd };
                return;
            }
        }
    }

    /** The thread, as a copy that may be changed. */
    #thread(id: string): Thread {
        const known = this.#threads.get(id) ?? newThread(id, 'Subagent', true);
        if (this.#copied.has(id) && this.#threads.has(id)) {
            return known;
        }
        const copy = { ...known, entries: [...known.entries] };
        this.#threads.set(id, copy);
        this.#copied.add(id);
        return copy;
    }

    #add(thread: string, entry: Entry) {
        this.#thread(thread).entries.push(entry);
    }

    #startTurn(at: string) {
        // a session that waited for an answer goes on with the same turn; messages wait for the next one
        const isSameTurn = this.next.stopReason?.type === 'requires_action';
        this.next.status = 'running';
        this.next.stopReason = undefined;
        if (isSameTurn) {
            return;
        }
        for (const message of this.next.queued) {
            this.#add(MAIN, message);
        }
        this.next.queued = [];
        this.next.turn = { ...NO_TURN, startedAt: at };
    }

    /** Nothing goes on after the end of a turn, whatever was left open by an interrupt. */
    #endTurn(at: string) {
        for (const id of this.next.openCalls) {
            this.#changeCall(id, { state: 'dropped', endedAt: at });
        }
        this.next.openCalls = [];
        for (const [id, thread] of this.#threads) {
            if (thread.isWorking || thread.preview !== '') {
                Object.assign(this.#thread(id), { isWorking: false, preview: '' });
            }
        }
    }

    #startCall(call: Call) {
        this.#calls.set(call.id, call);
        this.next.openCalls = [...this.next.openCalls, call.id];
        this.#add(call.thread, { kind: 'call', id: call.id, at: call.startedAt });
        // the text before the call came with a message of its own
        this.#thread(call.thread).preview = '';
    }

    #changeCall(id: string, change: Partial<Call>) {
        const call = this.#calls.get(id);
        if (call !== undefined) {
            this.#calls.set(id, { ...call, ...change });
        }
    }

    #endCall(id: string, change: Partial<Call>) {
        this.#changeCall(id, change);
        this.next.openCalls = this.next.openCalls.filter((open) => open !== id);
        const subagent = this.#calls.get(id)?.subagent;
        if (subagent !== undefined) {
            Object.assign(this.#thread(subagent), { isWorking: false, preview: '' });
        }
    }

    #finishCall(id: string, at: string, result: ContentBlock[], isError: boolean) {
        this.#endCall(id, { state: isError ? 'failed' : 'done', endedAt: at, result });
    }

    /** A message to a subagent goes on in the thread the subagent has already. */
    #continueSubagent(callId: string, at: string, name: string, input: unknown) {
        const subagent = name === 'message_subagent' ? field(input, 'subagent_id') : undefined;
        const thread = subagent === undefined ? undefined : this.#threads.get(subagent);
        if (subagent === undefined || thread === undefined || thread.isWorking) {
            return;
        }
        this.#changeCall(callId, { subagent });
        this.#thread(subagent).isWorking = true;
        this.#addPrompt(subagent, callId, at, input);
    }

    #addPrompt(thread: string, id: string, at: string, input: unknown) {
        const text = field(input, 'prompt');
        if (text !== undefined) {
            this.#add(thread, { kind: 'prompt', id, at, text });
        }
    }
}

/** A text inside a tool's input, which a model wrote and may look like anything. */
export function field(input: unknown, name: string): string | undefined {
    if (typeof input !== 'object' || input === null) {
        return undefined;
    }
    const value: unknown = Object.entries(input).find(([key]) => key === name)?.[1];
    return typeof value === 'string' ? value : undefined;
}
