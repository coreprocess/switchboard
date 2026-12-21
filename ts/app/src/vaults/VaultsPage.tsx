import {
    Badge,
    Button,
    MessageBar,
    MessageBarActions,
    MessageBarBody,
    MessageBarTitle,
} from '@fluentui/react-components';
import { AddRegular, DismissRegular } from '@fluentui/react-icons';
import { useQueries, useQuery } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { Vault } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { useNavigate, useSearchParams } from 'react-router';
import { api } from '../api.ts';
import { credentialsQuery, vaultsQuery } from '../queries.ts';
import { useCan, useSpace } from '../spaces/SpaceContext.ts';
import { ArchivedBadge } from '../ui/ArchivedBadge.tsx';
import type { Column } from '../ui/DataTable.tsx';
import { ListPage } from '../ui/ListPage.tsx';
import { Moment } from '../ui/Moment.tsx';
import { VaultDialog } from './VaultDialog.tsx';

/** What a sign-in to an MCP server came back with when it failed. */
function SignInError() {
    const [params, setParams] = useSearchParams();
    const error = params.get('sign_in_error');
    if (error === null) {
        return null;
    }
    return (
        <MessageBar intent="error" layout="multiline">
            <MessageBarBody>
                <MessageBarTitle>The sign-in did not work</MessageBarTitle> {error}
            </MessageBarBody>
            <MessageBarActions
                containerAction={
                    <Button
                        appearance="transparent"
                        icon={<DismissRegular />}
                        aria-label="Close"
                        onClick={() => setParams({}, { replace: true })}
                    />
                }
            />
        </MessageBar>
    );
}

export function VaultsPage() {
    const navigate = useNavigate();
    const space = useSpace();
    const canConfigure = useCan('configure');
    const [showsArchived, setShowsArchived] = useState(false);
    const [isCreating, setIsCreating] = useState(false);
    const vaults = useQuery(vaultsQuery(space.id, showsArchived));
    const credentials = useQueries({ queries: (vaults.data ?? []).map(({ id }) => credentialsQuery(id)) });
    const credentialsOf = (vault: Vault) => credentials[vaults.data?.indexOf(vault) ?? -1]?.data;

    const columns: Column<Vault>[] = [
        { label: 'Name', render: ({ display_name }) => display_name },
        {
            label: 'Credentials',
            render: (vault) => {
                const all = credentialsOf(vault);
                const attention = all?.filter(({ status }) => status === 'needs_attention').length ?? 0;
                return (
                    <>
                        {all?.length ?? ''} <ArchivedBadge archivedAt={vault.archived_at} />{' '}
                        {attention > 0 && (
                            <Badge appearance="tint" color="danger">
                                {attention === 1 ? '1 needs attention' : `${attention} need attention`}
                            </Badge>
                        )}
                    </>
                );
            },
        },
        { label: 'Changed', render: ({ updated_at }) => <Moment time={updated_at} /> },
    ];

    return (
        <>
            <ListPage
                title="Vaults"
                about="Credentials that sessions use without ever seeing them. Secrets go in and never come out."
                notice={<SignInError />}
                actions={
                    canConfigure && (
                        <Button appearance="primary" icon={<AddRegular />} onClick={() => setIsCreating(true)}>
                            New vault
                        </Button>
                    )
                }
                query={vaults}
                columns={columns}
                rowKey={({ id }) => id}
                rowLink={({ id }) => `/vaults/${id}`}
                rowText={(vault) => `${vault.display_name} ${vault.id}`}
                empty="There are no vaults yet."
                archived={{ isShown: showsArchived, onChange: setShowsArchived }}
            />
            {isCreating && (
                <VaultDialog
                    title="New vault"
                    submitLabel="Create"
                    submit={(display_name) =>
                        answer(api.POST('/v1/vaults', { body: { space_id: space.id, display_name } }))
                    }
                    onDone={({ id }) => navigate(`/vaults/${id}`)}
                    onClose={() => setIsCreating(false)}
                />
            )}
        </>
    );
}
