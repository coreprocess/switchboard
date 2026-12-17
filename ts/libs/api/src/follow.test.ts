import { expect, test } from 'vitest';
import { ApiError, SignInEndedError } from './error.ts';
import { type Connection, followSession, untilAnswered } from './follow.ts';

const encoder = new TextEncoder();

function event(seq: number) {
    return `event: event\ndata: ${JSON.stringify({ id: `sevt_${seq}`, seq, type: 'session.status_running' })}\n\n`;
}

function stream(...chunks: (string | Error)[]) {
    const body = new ReadableStream<Uint8Array>({
        pull(controller) {
            const chunk = chunks.shift();
            if (chunk === undefined) {
                controller.close();
            } else if (chunk instanceof Error) {
                controller.error(chunk);
            } else {
                controller.enqueue(encoder.encode(chunk));
            }
        },
    });
    return new Response(body);
}

/** Follows the given answers one after the other and stops when they are used up. */
async function follow(answers: (Response | Error)[]) {
    const stop = new AbortController();
    const seen = { starts: [] as number[], events: [] as number[], texts: [] as string[], pauses: [] as number[] };
    const connections: Connection[] = [];
    await followSession({
        afterSeq: 2,
        signal: stop.signal,
        open: async (afterSeq) => {
            seen.starts.push(afterSeq);
            const next = answers.shift();
            if (next instanceof Error || next === undefined) {
                throw next ?? new TypeError('no more answers');
            }
            return next;
        },
        onEvent: ({ seq }) => seen.events.push(seq),
        onText: ({ text }) => seen.texts.push(text),
        onConnection: (connection) => connections.push(connection),
        pause: async (milliseconds) => {
            seen.pauses.push(milliseconds);
            if (answers.length === 0) {
                stop.abort();
            }
        },
    });
    return { ...seen, connections };
}

test('goes on after the last event it saw, and leaves out what it knows', async () => {
    const result = await follow([
        stream(event(3), event(4), new TypeError('cut')),
        stream(event(4), 'event: text\ndata: {"text":"Hel"}\n\n', event(5)),
    ]);
    expect(result.starts).toEqual([2, 4]);
    expect(result.events).toEqual([3, 4, 5]);
    expect(result.texts).toEqual(['Hel']);
    expect(result.connections).toEqual(['connected', 'lost', 'connected']);
});

test('waits longer after every failure, and starts over when something arrived', async () => {
    const refused = new TypeError('Failed to fetch');
    const result = await follow([refused, refused, refused, stream(event(3)), refused]);
    expect(result.pauses).toEqual([1000, 2000, 4000, 1000, 1000]);
});

test('the regular end of a stream is no lost connection', async () => {
    const result = await follow([stream(), stream()]);
    expect(result.connections).toEqual(['connected', 'connected']);
});

test('stops when the server refuses', async () => {
    const gone = new ApiError(404, 'the session was not found');
    await expect(follow([gone])).rejects.toBe(gone);
    const busy = new ApiError(503, 'later');
    expect((await follow([busy])).connections).toEqual(['lost']);
});

/** What signing in throws when it finds no network: neither a `TypeError` nor a `DOMException`. */
const noToken = new Error('network_error: Network request failed');

test('goes on when no token could be fetched, and stops when the sign-in has ended', async () => {
    const result = await follow([stream(event(3)), noToken, stream(event(4))]);
    expect(result.events).toEqual([3, 4]);
    expect(result.connections).toEqual(['connected', 'lost', 'connected']);
    const ended = new SignInEndedError();
    await expect(follow([ended])).rejects.toBe(ended);
});

/** Sends a request that gets the given answers one after the other. */
async function ask(answers: (string | Error)[], signal = new AbortController().signal) {
    const pauses: number[] = [];
    const connections: Connection[] = [];
    const request = async () => {
        const next = answers.shift();
        if (next === undefined || next instanceof Error) {
            throw next ?? new Error('no more answers');
        }
        return next;
    };
    const answered = await untilAnswered(request, {
        signal,
        onConnection: (connection) => connections.push(connection),
        pause: async (milliseconds) => {
            pauses.push(milliseconds);
        },
    });
    return { answered, pauses, connections };
}

test('a request is repeated until it is answered', async () => {
    expect(await ask([noToken, new ApiError(503, 'later'), 'here'])).toEqual({
        answered: 'here',
        pauses: [1000, 2000],
        connections: ['lost', 'lost', 'connected'],
    });
});

test('a request is not repeated when that cannot help or nobody waits for it', async () => {
    const gone = new ApiError(404, 'the session was not found');
    await expect(ask([gone, 'never'])).rejects.toBe(gone);
    await expect(ask([noToken, 'never'], AbortSignal.abort())).rejects.toBe(noToken);
});
