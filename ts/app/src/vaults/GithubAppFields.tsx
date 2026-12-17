import type { CredentialAuth } from '@this/switchboard-api/types.ts';
import { cleanLines, LinesField, TextField } from '../ui/fields.tsx';

type GithubAppAuth = Extract<CredentialAuth, { type: 'github_app' }>;

export type GithubAppForm = {
    appId: string;
    key: string;
    identity: string;
    accounts: string[];
    variable: string;
    server: string;
};

export function githubAppForm(auth?: CredentialAuth): GithubAppForm {
    const app = auth?.type === 'github_app' ? auth : undefined;
    return {
        appId: app?.app_client_id ?? '',
        key: app?.key_url ?? '',
        identity: app?.identity_client_id ?? '',
        accounts: app?.accounts ?? [],
        variable: app?.secret_name ?? 'GITHUB_TOKEN',
        server: app?.mcp_server_url ?? '',
    };
}

export function githubAppAuth(form: GithubAppForm): GithubAppAuth {
    return {
        type: 'github_app',
        app_client_id: form.appId.trim(),
        key_url: form.key.trim(),
        identity_client_id: form.identity.trim() || null,
        accounts: cleanLines(form.accounts),
        secret_name: form.variable.trim(),
        mcp_server_url: form.server.trim() || null,
    };
}

type Props = { form: GithubAppForm; onChange: (form: GithubAppForm) => void };

export function GithubAppFields({ form, onChange }: Props) {
    const set = (change: Partial<GithubAppForm>) => onChange({ ...form, ...change });
    return (
        <>
            <TextField
                label="Client ID of the app"
                isRequired
                isMonospace
                hint="GitHub shows it in the app's settings."
                value={form.appId}
                onChange={(appId) => set({ appId })}
            />
            <TextField
                label="Key in Azure Key Vault"
                isRequired
                type="url"
                placeholder="https://example.vault.azure.net/keys/github-app"
                hint="Without a version, the key's current one signs."
                value={form.key}
                onChange={(key) => set({ key })}
            />
            <TextField
                label="Client ID of the managed identity that may sign"
                isMonospace
                hint="Empty when Switchboard's own identity may."
                value={form.identity}
                onChange={(identity) => set({ identity })}
            />
            <LinesField
                label="Accounts the app is installed for"
                isRequired
                placeholder="example-org"
                hint="One per line. Requests that name none of them get a token for the first one."
                value={form.accounts}
                onChange={(accounts) => set({ accounts })}
            />
            <TextField
                label="Variable"
                isRequired
                isMonospace
                hint="Scripts find the placeholder in it."
                value={form.variable}
                onChange={(variable) => set({ variable })}
            />
            <TextField
                label="Address of GitHub's MCP server"
                type="url"
                placeholder="https://api.githubcopilot.com/mcp/"
                hint="Exactly as the agent names it. Empty when only scripts use the app."
                value={form.server}
                onChange={(server) => set({ server })}
            />
        </>
    );
}
