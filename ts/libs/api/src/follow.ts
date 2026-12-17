// Follows a session over the event stream, across broken connections and the regular end of streams.

import { isFinalError } from './error.ts';
import { StreamParser } from './sse.ts';
import type { SessionEvent, TextPreview } from './types.ts';

/** The server sends a sign of life every 15 seconds; a connection that is silent for longer is dead. */
const SILENCE_MS = 45_000;
const FIRST_PAUSE_MS = 1_000;
const LONGEST_PAUSE_MS = 30_000;

export type Connection = 'connected' | 'lost';

/** Waits before the next attempt; tests pass their own. */
type Pause = (milliseconds: number, signal: AbortSignal) => Promise<void>;

export type Follower = {
    afterSeq: number;
    signal: AbortSignal;
    /** Opens a stream that begins after the given event. */
    open: (afterSeq: number, signal: AbortSignal) => Promise<Response>;
    onEvent: (event: SessionEvent) => void;
    onText: (text: TextPreview) => void;
    onConnection: (connection: Connection) => void;
    pause?: Pause;
};

type Persistence = { signal: AbortSignal; onConnection: (connection: Connection) => void; pause?: Pause };

/** Sends a request until it is answered. Throws when asking again cannot help, or when the signal ends it. */
export async function untilAnswered<T>(request: () => Promise<T>, persistence: Persistence): Promise<T> {
    const { signal, onConnection, pause = sleep } = persistence;
    for (let failures = 1; ; failures++) {
        try {
            const answered = await request();
            onConnection('connected');
            return answered;
        } catch (error) {
            if (signal.aborted || isFinalError(error)) {
                throw error;
            }
            onConnection('lost');
        }
        await pause(pauseAfter(failures), signal);
    }
}

/** Runs until the signal ends it. Throws when the server refuses, for example because the session was deleted. */
export async function followSession(follower: Follower): Promise<void> {
    const { signal, open, onEvent, onText, onConnection, pause = sleep } = follower;
    let seq = follower.afterSeq;
    let failures = 0;
    while (!signal.aborted) {
        const connection = new AbortController();
        const either = AbortSignal.any([signal, connection.signal]);
        let hasReceived = false;
        try {
            const response = await open(seq, either);
            onConnection('connected');
            for await (const message of messages(response, connection)) {
                hasReceived = true;
                if (message.event === 'event') {
                    const event: SessionEvent = JSON.parse(message.data);
                    if (event.seq > seq) {
                        seq = event.seq;
                        onEvent(event);
                    }
                }
                if (message.event === 'text') {
                    onText(JSON.parse(message.data));
                }
            }
            // the server ends every stream after a while: no reason to worry anyone
        } catch (error) {
            if (signal.aborted) {
                return;
            }
            if (isFinalError(error)) {
                throw error;
            }
            onConnection('lost');
        } finally {
            connection.abort();
        }
        failures = hasReceived ? 0 : failures + 1;
        await pause(pauseAfter(failures), signal);
    }
}

/** Twice as long after every failure in a row. */
function pauseAfter(failures: number) {
    return Math.min(FIRST_PAUSE_MS * 2 ** Math.max(failures - 1, 0), LONGEST_PAUSE_MS);
}

async function* messages(response: Response, connection: AbortController) {
    const reader = response.body?.getReader();
    if (reader === undefined) {
        return;
    }
    const parser = new StreamParser();
    while (true) {
        const timer = setTimeout(() => connection.abort(), SILENCE_MS);
        const { done, value } = await reader.read().finally(() => clearTimeout(timer));
        if (done) {
            return;
        }
        yield* parser.push(value);
    }
}

function sleep(milliseconds: number, signal: AbortSignal): Promise<void> {
    return new Promise((resolve) => {
        const finish = () => {
            clearTimeout(timer);
            signal.removeEventListener('abort', finish);
            resolve();
        };
        const timer = setTimeout(finish, milliseconds);
        signal.addEventListener('abort', finish);
    });
}
