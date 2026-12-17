import { answer } from '@this/switchboard-api/client.ts';
import { type Connection, followSession, untilAnswered } from '@this/switchboard-api/follow.ts';
import type { SessionEvent, TextPreview } from '@this/switchboard-api/types.ts';
import { useEffect, useState } from 'react';
import { api, sessionStream } from '../api.ts';
import { applyEvents, applyText, type Conversation, dropPreviews, EMPTY } from './conversation.ts';

/** The most the server returns at once. */
const PAGE = 1000;
/** What arrives within this time is shown together. */
const BATCH_MS = 60;

export type LiveConversation = {
    conversation: Conversation;
    /** The log is complete up to now. */
    isLoaded: boolean;
    connection: Connection;
    /** Why the session cannot be followed. */
    error?: unknown;
};

const START: LiveConversation = { conversation: EMPTY, isLoaded: false, connection: 'connected' };

/** Loads a session's log and follows it until the page is left. */
export function useConversation(sessionId: string): LiveConversation {
    const [live, setLive] = useState(START);

    useEffect(() => {
        const stop = new AbortController();
        setLive(START);
        follow(sessionId, stop.signal, (change) => {
            if (!stop.signal.aborted) {
                setLive(change);
            }
        }).catch((error: unknown) => {
            if (!stop.signal.aborted) {
                setLive((before) => ({ ...before, error }));
            }
        });
        return () => stop.abort();
    }, [sessionId]);

    return live;
}

type Change = (before: LiveConversation) => LiveConversation;

async function follow(sessionId: string, signal: AbortSignal, change: (change: Change) => void) {
    let afterSeq = 0;
    const onConnection = (connection: Connection) => change((before) => ({ ...before, connection }));
    while (!signal.aborted) {
        const params = { path: { id: sessionId }, query: { after_seq: afterSeq, limit: PAGE } };
        const request = () => answer(api.GET('/v1/sessions/{id}/events', { params, signal }));
        const { data } = await untilAnswered(request, { signal, onConnection });
        change((before) => ({ ...before, conversation: applyEvents(before.conversation, data) }));
        afterSeq = data.at(-1)?.seq ?? afterSeq;
        if (data.length < PAGE) {
            break;
        }
    }
    change((before) => ({ ...before, isLoaded: true }));

    const batch = new Batch((events, texts) =>
        change((before) => {
            const applied = applyEvents(before.conversation, events);
            return { ...before, conversation: texts.reduce(applyText, applied) };
        })
    );
    await followSession({
        afterSeq,
        signal,
        open: (seq, either) => sessionStream(sessionId, seq, either),
        onEvent: (event) => batch.addEvent(event),
        onText: (text) => batch.addText(text),
        onConnection: (connection) => {
            batch.flush();
            change((before) => ({ ...before, connection, conversation: dropPreviews(before.conversation) }));
        },
    });
}

/** Collects what arrives in quick succession, in its order. */
class Batch {
    #events: SessionEvent[] = [];
    #texts: TextPreview[] = [];
    #timer: ReturnType<typeof setTimeout> | undefined;
    readonly #deliver: (events: SessionEvent[], texts: TextPreview[]) => void;

    constructor(deliver: (events: SessionEvent[], texts: TextPreview[]) => void) {
        this.#deliver = deliver;
    }

    addEvent(event: SessionEvent) {
        // a message ends the text that came before it, so the two cannot change places
        if (this.#texts.length > 0) {
            this.flush();
        }
        this.#events.push(event);
        this.#schedule();
    }

    addText(text: TextPreview) {
        this.#texts.push(text);
        this.#schedule();
    }

    flush() {
        clearTimeout(this.#timer);
        this.#timer = undefined;
        const [events, texts] = [this.#events, this.#texts];
        this.#events = [];
        this.#texts = [];
        if (events.length > 0 || texts.length > 0) {
            this.#deliver(events, texts);
        }
    }

    #schedule() {
        this.#timer ??= setTimeout(() => this.flush(), BATCH_MS);
    }
}
