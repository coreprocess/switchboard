import type { Environment, McpConfiguration } from '@this/switchboard-api/types.ts';
import { expect, test } from 'vitest';
import { configurationOf, environmentsUsing, isSameServer } from './servers.ts';

const SERVER = 'https://mcp.example.com/mcp';

function environment(name: string, urls: string[]): Environment {
    return {
        id: `env_${name}`,
        space_id: 'space_1',
        name,
        networking: { type: 'limited' },
        mcp_servers: urls.map((url) => ({ name: 'demo', url })),
        created_at: '2026-01-01T00:00:00Z',
        updated_at: '2026-01-01T00:00:00Z',
    };
}

test('a slash at the end names the same server', () => {
    expect(isSameServer(SERVER, `${SERVER}/`)).toBe(true);
    expect(isSameServer(`${SERVER}//`, SERVER)).toBe(true);
    expect(isSameServer(SERVER, 'https://mcp.example.com/other')).toBe(false);
    expect(isSameServer(SERVER, 'https://MCP.example.com/mcp')).toBe(false);
});

test('a server finds its configuration and the environments that use it', () => {
    const stored: McpConfiguration = {
        server: SERVER,
        summary: '2 groups',
        revision: 7,
        saved_by: { id: 'ada', name: 'Ada' },
        saved_at: '2026-01-01T00:00:00Z',
    };
    expect(configurationOf([stored], `${SERVER}/`)).toBe(stored);
    expect(configurationOf([stored], 'https://other.example.com/mcp')).toBeUndefined();
    const environments = [
        environment('one', [`${SERVER}/`]),
        environment('two', ['https://other.example.com/mcp']),
        environment('three', []),
    ];
    expect(environmentsUsing(environments, SERVER).map(({ name }) => name)).toEqual(['one']);
});
