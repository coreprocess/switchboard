import { Button } from '@fluentui/react-components';
import { AddRegular } from '@fluentui/react-icons';
import { useQuery } from '@tanstack/react-query';
import type { Environment } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { useNavigate } from 'react-router';
import { environmentsQuery } from '../queries.ts';
import { useCan, useSpace } from '../spaces/SpaceContext.ts';
import { ArchivedBadge } from '../ui/ArchivedBadge.tsx';
import type { Column } from '../ui/DataTable.tsx';
import { ListPage } from '../ui/ListPage.tsx';
import { Moment } from '../ui/Moment.tsx';

function networkText({ config }: Environment): string {
    const { networking } = config;
    if (networking.type === 'unrestricted') {
        return 'The whole internet';
    }
    const parts = [
        ...(networking.allowed_hosts ?? []),
        networking.allow_package_managers ? 'package managers' : '',
        networking.allow_mcp_servers ? 'MCP servers' : '',
    ].filter((part) => part !== '');
    return parts.length === 0 ? 'Nothing' : parts.join(', ');
}

function packagesText({ config }: Environment): string {
    const { apt = [], npm = [], pip = [] } = config.packages ?? {};
    return [...apt, ...npm, ...pip].join(', ') || 'None';
}

const columns: Column<Environment>[] = [
    { label: 'Name', render: ({ name }) => name },
    {
        label: 'Description',
        render: ({ description, archived_at }) => (
            <>
                <ArchivedBadge archivedAt={archived_at} /> {description}
            </>
        ),
    },
    { label: 'Packages', render: packagesText },
    { label: 'Network', render: networkText },
    { label: 'Saved', render: ({ updated_at }) => <Moment time={updated_at} /> },
];

export function EnvironmentsPage() {
    const navigate = useNavigate();
    const space = useSpace();
    const canConfigure = useCan('configure');
    const [showsArchived, setShowsArchived] = useState(false);
    return (
        <ListPage
            title="Environments"
            about="What a session’s sandbox has installed, and which hosts it reaches."
            actions={
                canConfigure && (
                    <Button appearance="primary" icon={<AddRegular />} onClick={() => navigate('/environments/new')}>
                        New environment
                    </Button>
                )
            }
            query={useQuery(environmentsQuery(space.id, showsArchived))}
            columns={columns}
            rowKey={({ id }) => id}
            rowLink={({ id }) => `/environments/${id}`}
            rowText={(environment) => `${environment.name} ${environment.description ?? ''} ${environment.id}`}
            empty="There are no environments yet."
            archived={{ isShown: showsArchived, onChange: setShowsArchived }}
        />
    );
}
