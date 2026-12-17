import { Button } from '@fluentui/react-components';
import { AddRegular } from '@fluentui/react-icons';
import { useQuery } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { MemoryStore } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { useNavigate } from 'react-router';
import { api } from '../api.ts';
import { memoryStoresQuery } from '../queries.ts';
import { useIsAdmin } from '../signin/SignInContext.ts';
import { ArchivedBadge } from '../ui/ArchivedBadge.tsx';
import type { Column } from '../ui/DataTable.tsx';
import { ListPage } from '../ui/ListPage.tsx';
import { Moment } from '../ui/Moment.tsx';
import { StoreDialog } from './StoreDialog.tsx';

const columns: Column<MemoryStore>[] = [
    { label: 'Name', render: ({ name }) => name },
    {
        label: 'Description',
        render: ({ description, archived_at }) => (
            <>
                <ArchivedBadge archivedAt={archived_at} /> {description}
            </>
        ),
    },
    { label: 'Created', render: ({ created_at }) => <Moment time={created_at} /> },
];

export function MemoryStoresPage() {
    const navigate = useNavigate();
    const isAdmin = useIsAdmin();
    const [showsArchived, setShowsArchived] = useState(false);
    const [isCreating, setIsCreating] = useState(false);
    return (
        <>
            <ListPage
                title="Memory"
                about="Text files that outlive sessions and are shared between them."
                actions={
                    isAdmin && (
                        <Button appearance="primary" icon={<AddRegular />} onClick={() => setIsCreating(true)}>
                            New memory store
                        </Button>
                    )
                }
                query={useQuery(memoryStoresQuery(showsArchived))}
                columns={columns}
                rowKey={({ id }) => id}
                rowLink={({ id }) => `/memory/${id}`}
                rowText={(store) => `${store.name} ${store.description ?? ''} ${store.id}`}
                empty="There are no memory stores yet."
                archived={{ isShown: showsArchived, onChange: setShowsArchived }}
            />
            {isCreating && (
                <StoreDialog
                    title="New memory store"
                    submitLabel="Create"
                    submit={(body) => answer(api.POST('/v1/memory_stores', { body }))}
                    onDone={({ id }) => navigate(`/memory/${id}`)}
                    onClose={() => setIsCreating(false)}
                />
            )}
        </>
    );
}
