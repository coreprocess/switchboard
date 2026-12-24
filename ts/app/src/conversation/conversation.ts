// An agent's log as a conversation: what people read is put together from events that arrive one by one.
//
// Entries stand in the order things happened. A tool call is one entry; its decision and its result are joined to it
// later, and so is what changes on a card. Nothing here is changed in place: applying events returns a new conversation
// that shares everything that stayed the same, so React can skip it.

import type {
    Agent,
    AgentEvent,
    Block,
    CardAction,
    ContentBlock,
    FileRef,
    MessageArtifact,
    ProblemKind,
    Sender,
    TextPreview,
    Usage,
} from '@this/switchboard-api/types.ts';

type Happened<Kind extends string, Details = unknown> = { kind: Kind; id: string; at: string } & Details;

export type MessageEntry = Happened<
    'message',
    { from: Sender; text: string; files: FileRef[]; artifacts: MessageArtifact[]; card?: CardAction }
>;

export type Entry =
    | MessageEntry
    | Happened<'text', { text: string }>
    /** A file the agent offers for download. */
    | Happened<'file', { file: FileRef }>
    /** The agent placed a card here, or changed it; the card stands where it was changed last. */
    | Happened<'card', { cardId: string }>
    | Happened<'thinking', { summary: string }>
    /** Its details are in `calls`, under the same ID. */
    | Happened<'call'>
    /** The result of a call that took longer: the agent had gone on without it. */
    | Happened<'lateResult', { callId: string }>
    | Happened<'subagent', { agentId: string; name: string; isDeleted: boolean }>
    | Happened<'request', { model: string; usage: Usage; durationMs: number }>
    | Happened<'problem', { problem: ProblemKind; message: string; isRetrying: boolean }>
    | Happened<'compaction'>
    | Happened<'setup', { changes: string[] }>
    | Happened<'blocked', { block: Block }>
    | Happened<'rest', { isStopped: boolean; turn: Turn }>;

/** What the agent did since it woke: how long, how many requests, what they cost. */
export type Turn = { startedAt: string; requests: number; costUsd: number };

export type CallState = 'waiting' | 'running' | 'done' | 'failed' | 'refused';

export type Call = {
    id: string;
    name: string;
    server?: string;
    input: unknown;
    state: CallState;
    askedAt: string;
    /** When it began to run: after a person allowed it, if it had to wait for one. */
    startedAt: string;
    endedAt?: string;
    isLate: boolean;
    result: ContentBlock[];
    /** Who decided about it, and what they said. */
    decision?: { by: string; note?: string };
};

export type CardState = {
    content: unknown;
    /** What a click names, so that it does not count for a card that was changed meanwhile. */
    version: number;
    /** The event that placed the card or changed it last. */
    changedBy: string;
    /** Who clicked, and what the card sent; it takes no other click until the agent changes it. */
    answer?: { by: string; data: unknown };
};

type AgentState = Pick<Agent, 'status' | 'blocked' | 'is_stopped'>;

export type Conversation = {
    lastSeq: number;
    /** Absent until the log tells. */
    state?: AgentState;
    entries: readonly Entry[];
    calls: ReadonlyMap<string, Call>;
    cards: ReadonlyMap<string, CardState>;
    /** Calls without an end, oldest first. */
    openCalls: readonly string[];
    /** Messages the agent has not read yet. */
    unread: ReadonlySet<string>;
    /** Text the model is writing at this moment. */
    preview: string;
    /** The text of its latest answer: previews that arrive late repeat its end. */
    lastAnswer: string;
    turn: Turn;
    /** When the agent last began to think or lay down: what comes back for an earlier call is late. */
    wentOnAt: number;
};

const NO_TURN: Turn = { startedAt: '', requests: 0, costUsd: 0 };

export const EMPTY: Conversation = {
    lastSeq: 0,
    entries: [],
    calls: new Map(),
    cards: new Map(),
    openCalls: [],
    unread: new Set(),
    preview: '',
    lastAnswer: '',
    turn: NO_TURN,
    wentOnAt: 0,
};

/** The calls that wait for a person's decision. */
export function waitingCalls({ openCalls, calls }: Conversation): Call[] {
    return openCalls.flatMap((id) => {
        const call = calls.get(id);
        return call?.state === 'waiting' ? [call] : [];
    });
}

/** Adds events in the order of the log; what is known already is left out. */
export function applyEvents(conversation: Conversation, events: AgentEvent[]): Conversation {
    const draft = new Draft(conversation);
    for (const event of events) {
        if (event.seq > draft.next.lastSeq) {
            draft.next.lastSeq = event.seq;
            draft.apply(event);
        }
    }
    return draft.next;
}

/** Adds text a model is writing. It stays until the complete text arrives as an event. */
export function applyText(conversation: Conversation, { text }: TextPreview): Conversation {
    const preview = conversation.preview + text;
    return conversation.lastAnswer.endsWith(preview) ? conversation : { ...conversation, preview };
}

/** Forgets the preview: after a lost connection its beginning and its end no longer belong together. */
export function dropPreview(conversation: Conversation): Conversation {
    return { ...conversation, preview: '' };
}

type Mutable<T> = { -readonly [Key in keyof T]: T[Key] };

/** Applies a batch of events and copies each collection once for it. */
class Draft {
    readonly next: Mutable<Conversation>;
    readonly #entries: Entry[];
    readonly #calls: Map<string, Call>;
    readonly #cards: Map<string, CardState>;
    readonly #unread: Set<string>;

    constructor(conversation: Conversation) {
        this.#entries = [...conversation.entries];
        this.#calls = new Map(conversation.calls);
        this.#cards = new Map(conversation.cards);
        this.#unread = new Set(conversation.unread);
        this.next = {
            ...conversation,
            entries: this.#entries,
            calls: this.#calls,
            cards: this.#cards,
            unread: this.#unread,
        };
    }

    apply(event: AgentEvent) {
        const { id, created_at: at } = event;
        switch (event.type) {
            case 'message.received': {
                const { from, text, files = [], artifacts = [], card, read_at } = event;
                this.#add({ kind: 'message', id, at, from, text, files, artifacts, card: card ?? undefined });
                if (!read_at) {
                    this.#unread.add(id);
                }
                if (card) {
                    this.#changeCard(card.card_id, {
                        answer: { by: from.type === 'person' ? from.person.name : 'someone', data: card.data },
                    });
                }
                return;
            }
            case 'agent.text':
                this.#add({ kind: 'text', id, at, text: event.text });
                this.next.preview = '';
                this.next.lastAnswer += event.text;
                return;
            case 'agent.thinking':
                if (event.summary) {
                    this.#add({ kind: 'thinking', id, at, summary: event.summary });
                }
                return;
            case 'agent.file':
                this.#add({ kind: 'file', id, at, file: event.file });
                return;
            case 'agent.card': {
                const { card_id: cardId, content, version } = event;
                this.#cards.set(cardId, { content, version, changedBy: id });
                this.#add({ kind: 'card', id, at, cardId });
                return;
            }
            case 'call.started':
                this.#calls.set(id, {
                    id,
                    name: event.name,
                    server: event.mcp_server ?? undefined,
                    input: event.input,
                    state: event.needs_approval ? 'waiting' : 'running',
                    askedAt: at,
                    startedAt: at,
                    isLate: false,
                    result: [],
                });
                this.next.openCalls = [...this.next.openCalls, id];
                this.#add({ kind: 'call', id, at });
                // the text before the call came with an event of its own
                this.next.preview = '';
                return;
            case 'call.approval_needed':
                this.#changeCall(event.call_id, { state: 'waiting' });
                return;
            case 'call.decided': {
                const decision = { by: event.by.name, note: event.note ?? undefined };
                this.#changeCall(event.call_id, {
                    state: event.allowed ? 'running' : 'refused',
                    startedAt: at,
                    decision,
                });
                return;
            }
            case 'call.finished':
                this.#finishCall(id, at, event.call_id, event.content, event.is_error);
                return;
            case 'subagent.started':
            case 'subagent.deleted': {
                const { subagent_id: agentId, name, type } = event;
                this.#add({ kind: 'subagent', id, at, agentId, name, isDeleted: type === 'subagent.deleted' });
                return;
            }
            case 'context.compacted':
                this.#add({ kind: 'compaction', id, at });
                return;
            case 'setup.changed':
                this.#add({ kind: 'setup', id, at, changes: event.changes });
                return;
            case 'state.working':
                this.next.state = { status: 'working', is_stopped: false };
                this.next.turn = { ...NO_TURN, startedAt: at };
                return;
            case 'state.sleeping':
                this.#add({ kind: 'rest', id, at, isStopped: event.stopped ?? false, turn: this.next.turn });
                this.#rest({ status: 'sleeping', is_stopped: event.stopped ?? false }, at);
                return;
            case 'state.blocked':
                this.#add({ kind: 'blocked', id, at, block: event.block });
                this.#rest({ status: 'blocked', blocked: event.block, is_stopped: false }, at);
                return;
            case 'problem':
                this.#add({
                    kind: 'problem',
                    id,
                    at,
                    problem: event.kind,
                    message: event.message,
                    isRetrying: event.retrying,
                });
                // another attempt begins its text anew
                this.next.preview = '';
                return;
            case 'model.request': {
                const { model, usage, duration_ms: durationMs } = event;
                this.#add({ kind: 'request', id, at, model, usage, durationMs });
                this.next.lastAnswer = '';
                const { turn } = this.next;
                const costUsd = turn.costUsd + usage.list_cost_usd;
                this.next.turn = { ...turn, requests: turn.requests + 1, costUsd };
                this.#thought(Date.parse(at) - durationMs);
                return;
            }
        }
    }

    #add(entry: Entry) {
        this.#entries.push(entry);
    }

    #rest(state: AgentState, at: string) {
        this.next.state = state;
        this.next.preview = '';
        this.next.wentOnAt = Date.parse(at);
    }

    /** A request to the model that began at this time had everything in it that had happened until then. */
    #thought(startedAt: number) {
        this.next.wentOnAt = Math.max(this.next.wentOnAt, startedAt);
        if (this.#unread.size === 0) {
            return;
        }
        for (const entry of this.#entries) {
            if (entry.kind === 'message' && Date.parse(entry.at) <= startedAt) {
                this.#unread.delete(entry.id);
            }
        }
    }

    #changeCall(id: string, change: Partial<Call>) {
        const call = this.#calls.get(id);
        if (call !== undefined) {
            this.#calls.set(id, { ...call, ...change });
        }
    }

    #changeCard(id: string, change: Partial<CardState>) {
        const card = this.#cards.get(id);
        if (card !== undefined) {
            this.#cards.set(id, { ...card, ...change });
        }
    }

    #finishCall(id: string, at: string, callId: string, result: ContentBlock[], isError: boolean) {
        const call = this.#calls.get(callId);
        if (call === undefined) {
            return;
        }
        this.next.openCalls = this.next.openCalls.filter((open) => open !== callId);
        const isRefused = call.state === 'refused';
        const isLate = !isRefused && Date.parse(call.askedAt) < this.next.wentOnAt;
        const state = isRefused ? 'refused' : isError ? 'failed' : 'done';
        this.#calls.set(callId, { ...call, state, endedAt: at, result, isLate });
        if (isLate) {
            this.#add({ kind: 'lateResult', id, at, callId });
        }
    }
}
