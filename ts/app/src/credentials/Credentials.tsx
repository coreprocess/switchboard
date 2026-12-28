import { Badge, Button } from '@fluentui/react-components';
import { AddRegular, DeleteRegular, EditRegular, KeyResetRegular } from '@fluentui/react-icons';
import { useQuery } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { Credential, Environment } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { affectedNote } from '../affected/AffectedNote.tsx';
import { api } from '../api.ts';
import { credentialsQuery } from '../queries.ts';
import { useIsAdmin } from '../signin/SignInContext.ts';
import { useCan } from '../spaces/SpaceContext.ts';
import { ConfirmButton } from '../ui/ConfirmButton.tsx';
import { type Column, DataTable } from '../ui/DataTable.tsx';
import { EmptyNote } from '../ui/EmptyNote.tsx';
import { formatMoment } from '../ui/format.ts';
import { Loaded } from '../ui/Loaded.tsx';
import { useNotify } from '../ui/notify.tsx';
import { Section } from '../ui/Section.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { CheckButton } from './CheckButton.tsx';
import { CredentialDialog, type SavedCredential } from './CredentialDialog.tsx';
import { accountsText } from './githubAppForm.ts';
import { SecretDialog } from './SecretDialog.tsx';
import { SignInButton } from './SignInButton.tsx';
import { KINDS, worksWithoutSecret } from './words.ts';

function StatusView({ credential }: { credential: Credential }) {
    const { small } = useLayoutStyles();
    if (worksWithoutSecret(credential.auth)) {
        return (
            <Badge appearance="tint" color="informative">
                No secret needed
            </Badge>
        );
    }
    const { status, status_reason, expires_at } = credential;
    return (
        <>
            <Badge appearance="tint" color={status === 'active' ? 'success' : 'danger'}>
                {status === 'active' ? 'Ready' : 'Needs attention'}
            </Badge>
            {status_reason && <div>{status_reason}</div>}
            {status === 'active' && expires_at && (
                <div className={small}>The current token lasts until {formatMoment(expires_at)}; it is renewed.</div>
            )}
        </>
    );
}

function Purpose({ auth }: Pick<Credential, 'auth'>) {
    const { small } = useLayoutStyles();
    if (auth.type === 'github_app') {
        return (
            <>
                <code>{auth.secret_name}</code>
                {auth.mcp_server_url && <> and {auth.mcp_server_url}</>}
                <div className={small}>{accountsText(auth)}</div>
            </>
        );
    }
    if (auth.type !== 'environment_variable') {
        return <>{auth.mcp_server_url}</>;
    }
    return (
        <>
            <code>{auth.secret_name}</code>
            <div className={small}>for {auth.allowed_hosts.join(', ')}</div>
        </>
    );
}

type Open = { kind: 'new' } | { kind: 'edit'; credential: Credential } | ({ kind: 'secret' } & SavedCredential);

/** The credentials of an environment: what its agents use without ever seeing it. */
export function Credentials({ environment }: { environment: Environment }) {
    const { rowCentered } = useLayoutStyles();
    const notify = useNotify();
    const canEdit = useCan('configure');
    const isAdmin = useIsAdmin();
    const [open, setOpen] = useState<Open>();
    const close = () => setOpen(undefined);
    const credentials = useQuery(credentialsQuery(environment.id));

    const columns: Column<Credential>[] = [
        { label: 'Name', render: ({ display_name }) => <strong>{display_name}</strong> },
        { label: 'Kind', render: ({ auth }) => KINDS[auth.type] },
        { label: 'For', render: ({ auth }) => <Purpose auth={auth} /> },
        { label: 'Status', render: (credential) => <StatusView credential={credential} /> },
    ];
    if (canEdit) {
        columns.push({
            label: 'Actions',
            render: (credential) => {
                const { id, display_name: name, auth, status } = credential;
                return (
                    <div className={rowCentered}>
                        {auth.type === 'mcp_oauth' && <SignInButton credential={credential} />}
                        {worksWithoutSecret(auth) && <CheckButton credential={credential} />}
                        {(auth.type === 'static_bearer' || auth.type === 'environment_variable') && (
                            <Button
                                size="small"
                                appearance={status === 'active' ? 'secondary' : 'primary'}
                                icon={<KeyResetRegular />}
                                onClick={() => setOpen({ kind: 'secret', credential })}
                            >
                                {status === 'active' ? 'Replace secret' : 'Set secret'}
                            </Button>
                        )}
                        {/* what lends Switchboard's own standing is changed by admins only */}
                        {(isAdmin || !worksWithoutSecret(auth)) && (
                            <>
                                <Button
                                    size="small"
                                    appearance="subtle"
                                    icon={<EditRegular />}
                                    aria-label={`Change ${name}`}
                                    title={`Change ${name}`}
                                    onClick={() => setOpen({ kind: 'edit', credential })}
                                />
                                <ConfirmButton
                                    label="Delete"
                                    isIconOnly
                                    size="small"
                                    appearance="subtle"
                                    icon={<DeleteRegular />}
                                    question={`Delete the credential “${name}”?`}
                                    consequence={(queries) =>
                                        affectedNote(
                                            queries,
                                            'environments',
                                            environment.id,
                                            'They lose the access it gives at once, and its secret is removed for good.'
                                        )
                                    }
                                    action={() =>
                                        answer(api.DELETE('/v1/credentials/{id}', { params: { path: { id } } }))
                                    }
                                />
                            </>
                        )}
                    </div>
                );
            },
        });
    }
    return (
        <Section
            title="Credentials"
            about="Used for the MCP servers above and for requests of the agents’ scripts. Agents never see them: secrets go in and never come out."
            actions={
                canEdit && (
                    <Button icon={<AddRegular />} onClick={() => setOpen({ kind: 'new' })}>
                        New credential
                    </Button>
                )
            }
        >
            <Loaded query={credentials}>
                {(all) =>
                    all.length === 0 ? (
                        <EmptyNote>This environment has no credentials yet.</EmptyNote>
                    ) : (
                        <DataTable label="Credentials" rows={all} columns={columns} rowKey={({ id }) => id} />
                    )
                }
            </Loaded>
            {(open?.kind === 'new' || open?.kind === 'edit') && (
                <CredentialDialog
                    environmentId={environment.id}
                    credential={open.kind === 'edit' ? open.credential : undefined}
                    onDone={(saved) =>
                        saved.missing
                            ? setOpen({ kind: 'secret', ...saved })
                            : notify(`Saved ${saved.credential.display_name}`)
                    }
                    onClose={close}
                />
            )}
            {open?.kind === 'secret' && (
                <SecretDialog
                    credential={open.credential}
                    missing={open.missing}
                    onDone={() => notify(`Stored the secret of ${open.credential.display_name}`)}
                    onClose={close}
                />
            )}
        </Section>
    );
}
