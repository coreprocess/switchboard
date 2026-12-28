import { Field, MessageBar, MessageBarBody, Radio, RadioGroup } from '@fluentui/react-components';
import { answer } from '@this/switchboard-api/client.ts';
import type { Credential, CredentialAuth } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { api } from '../api.ts';
import { useIsAdmin } from '../signin/SignInContext.ts';
import { errorText } from '../ui/ErrorMessage.tsx';
import { FormDialog } from '../ui/FormDialog.tsx';
import { cleanLines, LinesField, TextField } from '../ui/fields.tsx';
import { hostProblem, newHosts } from '../ui/hosts.ts';
import { GithubAppFields } from './GithubAppFields.tsx';
import { githubAppAuth, githubAppForm } from './githubAppForm.ts';
import { storeSecret } from './storeSecret.ts';
import { KINDS, worksWithoutSecret } from './words.ts';

type Kind = CredentialAuth['type'];

const EXPLANATIONS: Record<Kind, string> = {
    static_bearer: 'Switchboard sends this token when it calls the server.',
    mcp_oauth: 'You sign in at the server once; Switchboard keeps the sign-in alive.',
    environment_variable:
        'Scripts see a placeholder in the variable. The real value is put in on the way to the allowed hosts.',
    github_app:
        'For scripts and GitHub’s MCP server. Azure Key Vault signs with the app’s key, so there is no secret to enter; each request gets a token of one hour.',
    azure_identity:
        'Switchboard signs in to the MCP server as itself, with its identity in Microsoft Entra ID. The installation’s configuration names the servers it may do this with.',
};
const isKind = (type: string): type is Kind => type in KINDS;
const ALL_KINDS = Object.keys(KINDS).filter(isKind);

/** A credential that was saved, with what is left to do when its secret could not be stored or was dropped. */
export type SavedCredential = { credential: Credential; missing?: { reason: string; secret: string } };

type Props = {
    environmentId: string;
    /** The credential to change; a new one when absent. Its kind and its server stay. */
    credential?: Credential;
    onDone: (saved: SavedCredential) => void;
    onClose: () => void;
};

export function CredentialDialog({ environmentId, credential, onDone, onClose }: Props) {
    const auth = credential?.auth;
    const isAdmin = useIsAdmin();
    const kinds = ALL_KINDS.filter((type) => isAdmin || !worksWithoutSecret({ type }));
    const [kind, setKind] = useState<Kind>(auth?.type ?? 'static_bearer');
    const [name, setName] = useState(credential?.display_name ?? '');
    const [server, setServer] = useState((auth && 'mcp_server_url' in auth && auth.mcp_server_url) || '');
    const [variable, setVariable] = useState(auth?.type === 'environment_variable' ? auth.secret_name : '');
    const [hosts, setHosts] = useState(auth?.type === 'environment_variable' ? auth.allowed_hosts : []);
    const [githubApp, setGithubApp] = useState(() => githubAppForm(auth));
    const [secret, setSecret] = useState('');

    const needsSecret = kind === 'static_bearer' || kind === 'environment_variable';

    const toAuth = (): CredentialAuth => {
        if (kind === 'github_app') {
            return githubAppAuth(githubApp);
        }
        return kind === 'environment_variable'
            ? { type: kind, secret_name: variable.trim(), allowed_hosts: cleanLines(hosts) }
            : { type: kind, mcp_server_url: server.trim() };
    };

    const submit = async (): Promise<SavedCredential> => {
        const body = { display_name: name, auth: toAuth() };
        if (credential !== undefined) {
            const params = { path: { id: credential.id } };
            const change = { ...body, based_on: credential.revision };
            const saved = await answer(api.PUT('/v1/credentials/{id}', { params, body: change }));
            const hasLostSecret = credential.status === 'active' && saved.status !== 'active';
            return { credential: saved, missing: hasLostSecret ? { reason: 'A host was added.', secret } : undefined };
        }
        const params = { path: { id: environmentId } };
        const added = await answer(api.POST('/v1/environments/{id}/credentials', { params, body }));
        if (!needsSecret || secret === '') {
            return { credential: added };
        }
        try {
            await storeSecret(added, secret);
            return { credential: added };
        } catch (error) {
            // the credential exists now: only its secret is left to do
            return { credential: added, missing: { reason: errorText(error), secret } };
        }
    };

    const isNew = credential === undefined;
    const added =
        auth?.type === 'environment_variable' && credential?.status === 'active'
            ? newHosts(cleanLines(hosts), auth.allowed_hosts)
            : [];
    return (
        <FormDialog
            title={isNew ? 'New credential' : `Change “${credential.display_name}”`}
            submitLabel={isNew ? 'Add' : 'Save'}
            submit={submit}
            onDone={onDone}
            onClose={onClose}
        >
            {isNew && (
                <Field label="Kind" hint={EXPLANATIONS[kind]}>
                    <RadioGroup
                        value={kind}
                        onChange={(_, data) => setKind(ALL_KINDS.find((one) => one === data.value) ?? kind)}
                    >
                        {kinds.map((one) => (
                            <Radio key={one} value={one} label={KINDS[one]} />
                        ))}
                    </RadioGroup>
                </Field>
            )}
            <TextField label="Name" isRequired value={name} onChange={setName} />
            {kind === 'github_app' && <GithubAppFields form={githubApp} onChange={setGithubApp} />}
            {kind === 'environment_variable' && (
                <>
                    <TextField
                        label="Variable"
                        isRequired
                        isMonospace
                        placeholder="API_TOKEN"
                        value={variable}
                        onChange={setVariable}
                    />
                    <LinesField
                        label="Hosts that may receive the secret"
                        isRequired
                        placeholder="api.example.com"
                        hint="One per line: example.com, or *.example.com for every name below it."
                        value={hosts}
                        problem={hostProblem(hosts)}
                        onChange={setHosts}
                    />
                    {added.length > 0 && (
                        <MessageBar intent="warning" layout="multiline">
                            <MessageBarBody>
                                The secret was not entered for {added.join(', ')}. When you save, it is removed, and you
                                enter it again.
                            </MessageBarBody>
                        </MessageBar>
                    )}
                </>
            )}
            {isNew && kind !== 'github_app' && kind !== 'environment_variable' && (
                <TextField
                    label="Address of the MCP server"
                    isRequired
                    type="url"
                    placeholder="https://mcp.example.com/mcp"
                    hint="Exactly as the environment names it."
                    value={server}
                    onChange={setServer}
                />
            )}
            {isNew && needsSecret && (
                <TextField
                    label={kind === 'static_bearer' ? 'Token' : 'Value'}
                    type="password"
                    hint="It is stored encrypted and never shown again. You can also enter it later."
                    value={secret}
                    onChange={setSecret}
                />
            )}
        </FormDialog>
    );
}
