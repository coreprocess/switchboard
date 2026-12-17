import { expect, test } from 'vitest';
import { StreamParser } from './sse.ts';

const encoder = new TextEncoder();

function parse(text: string, size: number) {
    const bytes = encoder.encode(text);
    const parser = new StreamParser();
    const messages = [];
    for (let start = 0; start < bytes.length; start += size) {
        messages.push(...parser.push(bytes.slice(start, start + size)));
    }
    return messages;
}

const STREAM =
    ': keep-alive\n\nevent: text\ndata: {"text":"Grüße 🎉"}\n\nevent: event\nid: 7\ndata: one\ndata: two\n\n';
const MESSAGES = [
    { event: 'text', data: '{"text":"Grüße 🎉"}' },
    { event: 'event', data: 'one\ntwo' },
];

test.each([1, 2, 3, 7, 1000])('messages survive portions of %i bytes', (size) => {
    expect(parse(STREAM, size)).toEqual(MESSAGES);
    expect(parse(STREAM.replaceAll('\n', '\r\n'), size)).toEqual(MESSAGES);
});

test('a message without its end is not delivered', () => {
    expect(parse('event: text\ndata: half\n', 5)).toEqual([]);
});

test('without a name it is a message', () => {
    expect(parse('data:x\n\n', 100)).toEqual([{ event: 'message', data: 'x' }]);
});
