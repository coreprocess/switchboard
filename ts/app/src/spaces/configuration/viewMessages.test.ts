import { expect, test } from 'vitest';
import { readHeight, readProtocolVersion, readToolCall, readViewMessage } from './viewMessages.ts';

test('only JSON-RPC messages of a known shape are read', () => {
    expect(readViewMessage({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'x' } })).toEqual({
        kind: 'request',
        id: 1,
        method: 'tools/call',
        params: { name: 'x' },
    });
    expect(readViewMessage({ jsonrpc: '2.0', method: 'ui/notifications/initialized' })).toEqual({
        kind: 'notification',
        method: 'ui/notifications/initialized',
        params: {},
    });
    expect(readViewMessage({ jsonrpc: '2.0', id: 'host-1', result: {} })).toEqual({ kind: 'answer', id: 'host-1' });
    expect(readViewMessage({ jsonrpc: '2.0', id: 'host-1', error: { code: 1, message: 'no' } })).toEqual({
        kind: 'answer',
        id: 'host-1',
    });
    const dropped = [
        undefined,
        null,
        'ui/initialize',
        [],
        { method: 'ping', id: 1 },
        { jsonrpc: '1.0', method: 'ping', id: 1 },
        { jsonrpc: '2.0', method: 7, id: 1 },
        { jsonrpc: '2.0', method: 'x'.repeat(101), id: 1 },
        { jsonrpc: '2.0', method: 'ping', id: {} },
        { jsonrpc: '2.0', method: 'ping', id: Number.NaN },
        { jsonrpc: '2.0', method: 'ping', id: 1, params: [] },
        { jsonrpc: '2.0', method: 'ping', id: 1, params: 'x' },
        { jsonrpc: '2.0', id: 1 },
        { jsonrpc: '2.0', result: {} },
    ];
    for (const data of dropped) {
        expect(readViewMessage(data), JSON.stringify(data)).toBeUndefined();
    }
});

test('a tool call is a name and an object, and nothing else of it goes on', () => {
    const meta = { 'io.github.coreprocess/configuration': { value: {} }, progressToken: 1 };
    expect(readToolCall({ name: 'check', arguments: { a: 1 }, _meta: meta })).toEqual({
        name: 'check',
        arguments: { a: 1 },
    });
    expect(readToolCall({ name: 'check' })).toEqual({ name: 'check', arguments: {} });
    for (const params of [
        {},
        { name: '' },
        { name: 1 },
        { name: 'check', arguments: [] },
        { name: 'x', arguments: 'y' },
    ]) {
        expect(readToolCall(params), JSON.stringify(params)).toBeUndefined();
    }
});

test('sizes and versions are read only when they are what they should be', () => {
    expect(readHeight({ width: 10, height: 320.5 })).toBe(320.5);
    for (const height of [undefined, '320', -1, Number.POSITIVE_INFINITY, Number.NaN]) {
        expect(readHeight({ height })).toBeUndefined();
    }
    expect(readProtocolVersion({ protocolVersion: '2026-01-26' })).toBe('2026-01-26');
    expect(readProtocolVersion({ protocolVersion: 1 })).toBeUndefined();
});
