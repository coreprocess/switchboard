// MCP servers by their address, as the server compares them (`is_same_server`): a slash at the end makes no other
// server of it.

import type { Environment, McpConfiguration } from '@this/switchboard-api/types.ts';

function key(address: string): string {
    return address.replace(/\/+$/, '');
}

export function isSameServer(left: string, right: string): boolean {
    return key(left) === key(right);
}

/** What is stored for the server. */
export function configurationOf(stored: McpConfiguration[], server: string): McpConfiguration | undefined {
    return stored.find((one) => isSameServer(one.server, server));
}

/** The environments that name the server: each has a credential of its own for it, or none. */
export function environmentsUsing(environments: Environment[], server: string): Environment[] {
    return environments.filter(({ mcp_servers = [] }) => mcp_servers.some(({ url }) => isSameServer(url, server)));
}
