// Server-sent events from a `fetch` body. `EventSource` cannot send the access token in a header.

export type StreamMessage = { event: string; data: string };

/** Puts a byte stream that is cut anywhere back together to messages. */
export class StreamParser {
    #decoder = new TextDecoder();
    #rest = '';
    #event = '';
    #data: string[] = [];

    push(bytes: Uint8Array): StreamMessage[] {
        this.#rest += this.#decoder.decode(bytes, { stream: true });
        // a carriage return at the very end may be the first half of a line end
        const complete = this.#rest.endsWith('\r') ? this.#rest.slice(0, -1) : this.#rest;
        const lines = complete.split(/\r\n|\n|\r/);
        const unfinished = lines.pop() ?? '';
        this.#rest = unfinished + this.#rest.slice(complete.length);
        return lines.flatMap((line) => this.#line(line) ?? []);
    }

    #line(line: string): StreamMessage | undefined {
        if (line === '') {
            return this.#finish();
        }
        const colon = line.indexOf(':');
        const field = colon < 0 ? line : line.slice(0, colon);
        const value = colon < 0 ? '' : line.slice(colon + 1).replace(/^ /, '');
        if (field === 'event') {
            this.#event = value;
        }
        if (field === 'data') {
            this.#data.push(value);
        }
        return undefined;
    }

    #finish(): StreamMessage | undefined {
        const message = { event: this.#event || 'message', data: this.#data.join('\n') };
        const hasData = this.#data.length > 0;
        this.#event = '';
        this.#data = [];
        return hasData ? message : undefined;
    }
}
