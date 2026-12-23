import { Button } from '@fluentui/react-components';
import { AddRegular } from '@fluentui/react-icons';
import { useQuery } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { SpaceView } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { useNavigate } from 'react-router';
import { api } from '../api.ts';
import { spacesQuery } from '../queries.ts';
import type { Column } from '../ui/DataTable.tsx';
import { FormDialog } from '../ui/FormDialog.tsx';
import { TextField } from '../ui/fields.tsx';
import { ListPage } from '../ui/ListPage.tsx';
import { Moment } from '../ui/Moment.tsx';
import { AdminsOnly } from './AdminsOnly.tsx';
import { withSpace } from './chosenSpace.ts';
import { retentionText } from './spaceForm.ts';

const columns: Column<SpaceView>[] = [
    { label: 'Name', render: ({ name }) => name },
    { label: 'Allowed MCP servers', isNumber: true, render: ({ mcp_servers }) => mcp_servers?.length ?? 0 },
    { label: 'Deletes agents after', render: ({ retention_days }) => retentionText(retention_days) },
    { label: 'Changed', render: ({ updated_at }) => <Moment time={updated_at} /> },
];

function NewSpaceDialog({ onClose }: { onClose: () => void }) {
    const navigate = useNavigate();
    const [name, setName] = useState('');
    return (
        <FormDialog
            title="New workspace"
            submitLabel="Create"
            submit={() => answer(api.POST('/v1/spaces', { body: { name, mcp_servers: [] } }))}
            // whoever creates a workspace goes on by filling it
            onDone={({ id }) => navigate(`/workspaces/${id}`, { state: withSpace(id) })}
            onClose={onClose}
        >
            <TextField label="Name" isRequired value={name} onChange={setName} />
        </FormDialog>
    );
}

function Spaces() {
    const [isCreating, setIsCreating] = useState(false);
    return (
        <>
            <ListPage
                title="Workspaces"
                about="A workspace holds agents and everything they need. People see and do in it what you allow them."
                actions={
                    <Button appearance="primary" icon={<AddRegular />} onClick={() => setIsCreating(true)}>
                        New workspace
                    </Button>
                }
                query={useQuery(spacesQuery)}
                columns={columns}
                rowKey={({ id }) => id}
                rowLink={({ id }) => `/workspaces/${id}`}
                rowText={({ name, id }) => `${name} ${id}`}
                empty="There are no workspaces yet."
            />
            {isCreating && <NewSpaceDialog onClose={() => setIsCreating(false)} />}
        </>
    );
}

export function SpacesPage() {
    return (
        <AdminsOnly title="Workspaces">
            <Spaces />
        </AdminsOnly>
    );
}
