import type { CredentialAuth, CredentialCheck } from '@this/switchboard-api/types.ts';
import { cleanLines } from '../ui/fields.tsx';

type GithubAppAuth = Extract<CredentialAuth, { type: 'github_app' }>;

export type GithubAppForm = {
    appId: string;
    key: string;
    identity: string;
    /** For every account the app is installed for, also later ones; the list may be empty then. */
    isForAll: boolean;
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
        isForAll: app?.all_accounts ?? false,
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
        all_accounts: form.isForAll,
        secret_name: form.variable.trim(),
        mcp_server_url: form.server.trim() || null,
    };
}

/** The accounts a credential is for, in a few words. */
export function accountsText({ accounts, all_accounts: isForAll }: GithubAppAuth): string {
    if (!isForAll) {
        return `for ${accounts.join(', ')}`;
    }
    const [first] = accounts;
    return first === undefined
        ? 'for every account the app is installed for'
        : `for every account the app is installed for, ${first} first`;
}

/** What a check did, as the person is told: no more than was tried. */
export function checkText(name: string, check: CredentialCheck): string {
    const { installed_accounts: installed, token_accounts: tokens } = check;
    if (tokens.length === 0) {
        return `${name} works`;
    }
    const got = `got a token for ${tokens.join(', ')}`;
    if (installed === undefined || installed === null) {
        return `${name}: ${got}`;
    }
    const accounts = installed === 1 ? '1 account' : `${installed} accounts`;
    return `${name}: the app is installed for ${accounts}; ${got}`;
}
