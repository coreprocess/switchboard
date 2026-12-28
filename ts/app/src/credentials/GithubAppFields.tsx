import { LinesField, SwitchField, TextField } from '../ui/fields.tsx';
import type { GithubAppForm } from './githubAppForm.ts';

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
            <SwitchField
                label="Every account the app is installed for"
                hint="Also those it is installed for later: Switchboard asks GitHub for them, and agents get the app’s rights in each. Only for an app whose installations you control: whoever can install it joins the credential. Otherwise keep a list."
                value={form.isForAll}
                onChange={(isForAll) => set({ isForAll })}
            />
            <LinesField
                label="Accounts the app is installed for"
                isRequired={!form.isForAll}
                placeholder="example-org"
                hint={
                    form.isForAll
                        ? 'One per line. Requests that name no account of the app get a token for the first one, so name at least that one: without a list it is the oldest installation, which can change by itself.'
                        : 'One per line. Requests that name none of them get a token for the first one.'
                }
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
                hint="Exactly as the environment names it. Empty when only scripts use the app."
                value={form.server}
                onChange={(server) => set({ server })}
            />
        </>
    );
}
