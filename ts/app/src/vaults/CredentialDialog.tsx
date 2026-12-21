import { Field, Radio, RadioGroup } from '@fluentui/react-components';
import { answer } from '@this/switchboard-api/client.ts';
import type { Credential, CredentialAuth } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { api } from '../api.ts';
import { useIsAdmin } from '../signin/SignInContext.ts';
import { errorText } from '../ui/ErrorMessage.tsx';
import { FormDialog } from '../ui/FormDialog.tsx';
import { cleanLines, LinesField, TextField } from '../ui/fields.tsx';
import { hostProblem } from '../ui/hosts.ts';
import { GithubAppFields, githubAppAuth, githubAppForm } from './GithubAppFields.tsx';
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
const ALL_KINDS = Object.keys(KINDS) as Kind[];

type Props = {
    vaultId: string;
    /** The credential to change; a new one when absent. Its kind and its server stay. */
    credential?: Credential;
    onDone: (credential: Credential) => void;
    onClose: () => void;
};

export function CredentialDialog({ vaultId, credential, onDone, onClose }: Props) {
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
    // set when the credential exists already but its secret was refused: the next attempt sends only that
    const [created, setCreated] = useState<Credential>();

    const needsSecret = kind === 'static_bearer' || kind === 'environment_variable';

    const toAuth = (): CredentialAuth => {
        if (kind === 'github_app') {
            return githubAppAuth(githubApp);
        }
        return kind === 'environment_variable'
            ? { type: kind, secret_name: variable.trim(), allowed_hosts: cleanLines(hosts) }
            : { type: kind, mcp_server_url: server.trim() };
    };

    const submit = async () => {
        const body = { display_name: name, auth: toAuth() };
        if (credential !== undefined) {
            return answer(api.PUT('/v1/credentials/{id}', { params: { path: { id: credential.id } }, body }));
        }
        const params = { path: { id: vaultId } };
        const added = created ?? (await answer(api.POST('/v1/vaults/{id}/credentials', { params, body })));
        if (needsSecret && secret !== '') {
            setCreated(added);
            await storeSecret(added.id, secret).catch((error: unknown) => {
                throw new Error(`The credential was created, but its secret was not stored: ${errorText(error)}`);
            });
        }
        return added;
    };

    const isNew = credential === undefined;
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
                </>
            )}
            {isNew && kind !== 'github_app' && kind !== 'environment_variable' && (
                <TextField
                    label="Address of the MCP server"
                    isRequired
                    type="url"
                    placeholder="https://mcp.example.com/mcp"
                    hint="Exactly as the agent names it."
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
