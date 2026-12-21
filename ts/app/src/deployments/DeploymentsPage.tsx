import { Button } from '@fluentui/react-components';
import { AddRegular, PlayRegular } from '@fluentui/react-icons';
import { useQuery } from '@tanstack/react-query';
import type { Deployment } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { useNavigate } from 'react-router';
import { agentsQuery, deploymentsQuery, environmentsQuery } from '../queries.ts';
import { StartSessionDialog } from '../sessions/StartSessionDialog.tsx';
import { useCan, useSpace } from '../spaces/SpaceContext.ts';
import { ArchivedBadge } from '../ui/ArchivedBadge.tsx';
import type { Column } from '../ui/DataTable.tsx';
import { formatUsd } from '../ui/format.ts';
import { ListPage } from '../ui/ListPage.tsx';
import { Moment } from '../ui/Moment.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';

export function DeploymentsPage() {
    const navigate = useNavigate();
    const space = useSpace();
    const canConfigure = useCan('configure');
    const canRun = useCan('run');
    const { small } = useLayoutStyles();
    const [showsArchived, setShowsArchived] = useState(false);
    const [starting, setStarting] = useState<string>();
    const agents = useQuery(agentsQuery(space.id, true)).data;
    const environments = useQuery(environmentsQuery(space.id, true)).data;

    const setUp: Column<Deployment>[] = [
        {
            label: 'Agent',
            render: ({ agent }) => (
                <>
                    {agents?.find(({ id }) => id === agent.id)?.name ?? agent.id}
                    <div className={small}>{agent.version ? `version ${agent.version}` : 'newest version'}</div>
                </>
            ),
        },
        {
            label: 'Environment',
            render: ({ environment_id }) =>
                environments?.find(({ id }) => id === environment_id)?.name ?? environment_id,
        },
    ];
    const actions: Column<Deployment> = {
        label: 'Actions',
        hasControls: true,
        render: ({ id, name, archived_at }) =>
            !archived_at && (
                <Button
                    size="small"
                    icon={<PlayRegular />}
                    aria-label={`Start a session of ${name}`}
                    onClick={() => setStarting(id)}
                >
                    Start
                </Button>
            ),
    };
    const columns: Column<Deployment>[] = [
        { label: 'Name', render: ({ name }) => name },
        {
            label: 'Description',
            render: ({ description, archived_at }) => (
                <>
                    <ArchivedBadge archivedAt={archived_at} /> {description}
                </>
            ),
        },
        // how a deployment is put together says something to who may see its parts
        ...(canConfigure ? setUp : []),
        { label: 'Local agents', render: ({ for_local_agents }) => (for_local_agents ? 'Can talk to it' : 'No') },
        {
            label: 'Budget',
            isNumber: true,
            render: ({ budget }) => (budget ? formatUsd(budget.max_list_cost_usd) : 'None'),
        },
        { label: 'Saved', render: ({ updated_at }) => <Moment time={updated_at} /> },
        ...(canRun ? [actions] : []),
    ];

    return (
        <>
            <ListPage
                title="Deployments"
                about="An agent with everything a session needs: environment, credentials, memory and budget."
                actions={
                    canConfigure && (
                        <Button appearance="primary" icon={<AddRegular />} onClick={() => navigate('/deployments/new')}>
                            New deployment
                        </Button>
                    )
                }
                query={useQuery(deploymentsQuery(space.id, showsArchived))}
                columns={columns}
                rowKey={({ id }) => id}
                rowLink={({ id }) => `/deployments/${id}`}
                rowText={(deployment) => `${deployment.name} ${deployment.description ?? ''} ${deployment.id}`}
                empty="There are no deployments yet."
                archived={{ isShown: showsArchived, onChange: setShowsArchived }}
            />
            {starting !== undefined && (
                <StartSessionDialog deploymentId={starting} onClose={() => setStarting(undefined)} />
            )}
        </>
    );
}
