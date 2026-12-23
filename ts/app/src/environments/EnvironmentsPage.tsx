import { Badge, Button } from '@fluentui/react-components';
import { AddRegular } from '@fluentui/react-icons';
import { useQueries, useQuery } from '@tanstack/react-query';
import type { Environment } from '@this/switchboard-api/types.ts';
import { useNavigate } from 'react-router';
import { credentialsQuery, environmentsQuery } from '../queries.ts';
import { useCan, useSpace } from '../spaces/SpaceContext.ts';
import type { Column } from '../ui/DataTable.tsx';
import { ListPage } from '../ui/ListPage.tsx';
import { Moment } from '../ui/Moment.tsx';

function networkText({ networking }: Environment): string {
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

function packagesText({ packages }: Environment): string {
    const { apt = [], npm = [], pip = [] } = packages ?? {};
    return [...apt, ...npm, ...pip].join(', ') || 'None';
}

export function EnvironmentsPage() {
    const navigate = useNavigate();
    const space = useSpace();
    const canConfigure = useCan('configure');
    const environments = useQuery(environmentsQuery(space.id));
    const credentials = useQueries({ queries: (environments.data ?? []).map(({ id }) => credentialsQuery(id)) });
    const credentialsOf = (environment: Environment) =>
        credentials[environments.data?.indexOf(environment) ?? -1]?.data;

    const columns: Column<Environment>[] = [
        { label: 'Name', render: ({ name }) => name },
        { label: 'Description', render: ({ description }) => description ?? '' },
        { label: 'Packages', render: packagesText },
        { label: 'Network', render: networkText },
        {
            label: 'MCP servers',
            render: ({ mcp_servers = [] }) => mcp_servers.map(({ name }) => name).join(', ') || 'None',
        },
        {
            label: 'Credentials',
            render: (environment) => {
                const all = credentialsOf(environment);
                const attention = all?.filter(({ status }) => status === 'needs_attention').length ?? 0;
                return (
                    <>
                        {all?.length ?? ''}{' '}
                        {attention > 0 && (
                            <Badge appearance="tint" color="danger">
                                {attention === 1 ? '1 needs attention' : `${attention} need attention`}
                            </Badge>
                        )}
                    </>
                );
            },
        },
        { label: 'Saved', render: ({ updated_at }) => <Moment time={updated_at} /> },
    ];

    return (
        <ListPage
            title="Environments"
            about="What agents work in: installed packages, hosts they reach, tools, MCP servers and credentials. Every agent has one."
            actions={
                canConfigure && (
                    <Button appearance="primary" icon={<AddRegular />} onClick={() => navigate('/environments/new')}>
                        New environment
                    </Button>
                )
            }
            query={environments}
            columns={columns}
            rowKey={({ id }) => id}
            rowLink={({ id }) => `/environments/${id}`}
            rowText={(environment) => `${environment.name} ${environment.description ?? ''} ${environment.id}`}
            empty="There are no environments yet."
        />
    );
}
