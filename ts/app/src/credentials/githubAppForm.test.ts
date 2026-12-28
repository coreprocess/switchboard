import { expect, test } from 'vitest';
import { accountsText, checkText, githubAppAuth, githubAppForm } from './githubAppForm.ts';

const auth = {
    type: 'github_app' as const,
    app_client_id: 'Iv1.0000000000000000',
    key_url: 'https://example.vault.azure.net/keys/app',
    identity_client_id: null,
    accounts: ['acme', 'acme-labs'],
    all_accounts: false,
    secret_name: 'GITHUB_TOKEN',
    mcp_server_url: 'https://mcp.example.com/',
};

test('a GitHub App survives the way through the form', () => {
    expect(githubAppAuth(githubAppForm(auth))).toEqual(auth);
    const forAll = { ...auth, accounts: [], all_accounts: true };
    expect(githubAppAuth(githubAppForm(forAll))).toEqual(forAll);
});

test('a credential from before the switch is for the accounts it names', () => {
    const { all_accounts: _, ...stored } = auth;
    expect(githubAppForm(stored).isForAll).toBe(false);
    expect(githubAppAuth(githubAppForm(stored))).toEqual(auth);
    expect(githubAppForm().isForAll).toBe(false);
});

test('an empty list alone never means every account', () => {
    const form = githubAppForm(auth);
    expect(githubAppAuth({ ...form, accounts: ['', ' '] })).toMatchObject({ accounts: [], all_accounts: false });
    const forAll = githubAppAuth({ ...form, accounts: [' acme ', ''], isForAll: true });
    expect(forAll).toMatchObject({ accounts: ['acme'], all_accounts: true });
});

test('says which accounts a credential is for', () => {
    expect(accountsText(auth)).toBe('for acme, acme-labs');
    expect(accountsText({ ...auth, all_accounts: true })).toBe(
        'for every account the app is installed for, acme first'
    );
    expect(accountsText({ ...auth, accounts: [], all_accounts: true })).toBe(
        'for every account the app is installed for'
    );
});

test('says what a check did, and no more', () => {
    expect(checkText('GitHub', { installed_accounts: 37, token_accounts: ['acme'] })).toBe(
        'GitHub: the app is installed for 37 accounts; got a token for acme'
    );
    expect(checkText('GitHub', { installed_accounts: 1, token_accounts: ['acme'] })).toBe(
        'GitHub: the app is installed for 1 account; got a token for acme'
    );
    expect(checkText('GitHub', { token_accounts: ['acme', 'acme-labs'] })).toBe(
        'GitHub: got a token for acme, acme-labs'
    );
    expect(checkText('Own', { installed_accounts: null, token_accounts: [] })).toBe('Own works');
});
