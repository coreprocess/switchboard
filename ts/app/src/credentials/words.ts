import type { CredentialAuth } from '@this/switchboard-api/types.ts';

export const KINDS: Record<CredentialAuth['type'], string> = {
    static_bearer: 'Token for an MCP server',
    mcp_oauth: 'Sign-in to an MCP server',
    environment_variable: 'Variable for scripts',
    github_app: 'GitHub App',
    azure_identity: 'Switchboard’s own identity',
};

/** Credentials that lend Switchboard's own standing; only administrators create and change them. */
export const worksWithoutSecret = ({ type }: Pick<CredentialAuth, 'type'>) =>
    type === 'github_app' || type === 'azure_identity';
