import { Badge, Button } from '@fluentui/react-components';
import { AddRegular, ArchiveRegular, DeleteRegular, EditRegular, KeyResetRegular } from '@fluentui/react-icons';
import { useQuery } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { Credential, CredentialAuth, Vault } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { useNavigate, useParams } from 'react-router';
import { api } from '../api.ts';
import { credentialsQuery, vaultQuery } from '../queries.ts';
import { useIsAdmin } from '../signin/SignInContext.ts';
import { useCan } from '../spaces/SpaceContext.ts';
import { OfSpace } from '../spaces/SpaceProvider.tsx';
import { ArchivedBadge } from '../ui/ArchivedBadge.tsx';
import { ConfirmButton } from '../ui/ConfirmButton.tsx';
import { CopyableId } from '../ui/CopyableId.tsx';
import { type Column, DataTable } from '../ui/DataTable.tsx';
import { EmptyNote } from '../ui/EmptyNote.tsx';
import { formatMoment } from '../ui/format.ts';
import { Loaded } from '../ui/Loaded.tsx';
import { useNotify } from '../ui/notify.tsx';
import { Page } from '../ui/Page.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { CheckButton } from './CheckButton.tsx';
import { CredentialDialog } from './CredentialDialog.tsx';
import { SecretDialog } from './SecretDialog.tsx';
import { SignInButton } from './SignInButton.tsx';
import { VaultDialog } from './VaultDialog.tsx';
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
                <div className={small}>for {auth.accounts.join(', ')}</div>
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

type Open = { kind: 'new' } | { kind: 'rename' } | { kind: 'edit' | 'secret'; credential: Credential };

function Credentials({ vault, onOpen }: { vault: Vault; onOpen: (open: Open) => void }) {
    const { rowCentered } = useLayoutStyles();
    const canEdit = useCan('configure') && !vault.archived_at;
    const isAdmin = useIsAdmin();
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
                                onClick={() => onOpen({ kind: 'secret', credential })}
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
                                    onClick={() => onOpen({ kind: 'edit', credential })}
                                />
                                <ConfirmButton
                                    label="Delete"
                                    isIconOnly
                                    size="small"
                                    appearance="subtle"
                                    icon={<DeleteRegular />}
                                    question={`Delete the credential “${name}”?`}
                                    consequence="Its secret is removed for good. Sessions that use this vault lose access at once."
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
        <Loaded query={useQuery(credentialsQuery(vault.id))}>
            {(credentials) =>
                credentials.length === 0 ? (
                    <EmptyNote>This vault has no credentials yet.</EmptyNote>
                ) : (
                    <DataTable label="Credentials" rows={credentials} columns={columns} rowKey={({ id }) => id} />
                )
            }
        </Loaded>
    );
}

function VaultView({ vault }: { vault: Vault }) {
    const navigate = useNavigate();
    const notify = useNotify();
    const canEdit = useCan('configure') && !vault.archived_at;
    const [open, setOpen] = useState<Open>();
    const close = () => setOpen(undefined);
    const params = { path: { id: vault.id } };
    return (
        <Page
            title={vault.display_name}
            parent={{ label: 'Vaults', to: '/vaults' }}
            about={
                <>
                    <ArchivedBadge archivedAt={vault.archived_at} /> <CopyableId id={vault.id} />
                </>
            }
            actions={
                canEdit && (
                    <>
                        <Button appearance="primary" icon={<AddRegular />} onClick={() => setOpen({ kind: 'new' })}>
                            New credential
                        </Button>
                        <Button icon={<EditRegular />} onClick={() => setOpen({ kind: 'rename' })}>
                            Rename
                        </Button>
                        <ConfirmButton
                            label="Archive"
                            icon={<ArchiveRegular />}
                            question={`Archive the vault “${vault.display_name}”?`}
                            consequence="All of its credentials are deleted for good."
                            action={() => answer(api.POST('/v1/vaults/{id}/archive', { params }))}
                            onDone={() => navigate('/vaults')}
                        />
                    </>
                )
            }
        >
            <Credentials vault={vault} onOpen={setOpen} />
            {open?.kind === 'rename' && (
                <VaultDialog
                    title={`Rename “${vault.display_name}”`}
                    submitLabel="Save"
                    name={vault.display_name}
                    submit={(display_name) => answer(api.PUT('/v1/vaults/{id}', { params, body: { display_name } }))}
                    onClose={close}
                />
            )}
            {(open?.kind === 'new' || open?.kind === 'edit') && (
                <CredentialDialog
                    vaultId={vault.id}
                    credential={open.kind === 'edit' ? open.credential : undefined}
                    onDone={({ display_name }) => notify(`Saved ${display_name}`)}
                    onClose={close}
                />
            )}
            {open?.kind === 'secret' && (
                <SecretDialog
                    credential={open.credential}
                    onDone={() => notify(`Stored the secret of ${open.credential.display_name}`)}
                    onClose={close}
                />
            )}
        </Page>
    );
}

export function VaultPage() {
    const { id = '' } = useParams();
    return (
        <Loaded query={useQuery(vaultQuery(id))}>
            {(vault) => (
                <OfSpace spaceId={vault.space_id}>
                    <VaultView key={vault.id} vault={vault} />
                </OfSpace>
            )}
        </Loaded>
    );
}
