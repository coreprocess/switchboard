import { Button } from '@fluentui/react-components';
import { AddRegular, ArrowImportRegular } from '@fluentui/react-icons';
import { useQuery } from '@tanstack/react-query';
import type { Agent } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { useNavigate } from 'react-router';
import { ProcessingBadge } from '../models/ProcessingBadge.tsx';
import { agentsQuery, modelsQuery } from '../queries.ts';
import { useCan, useSpace } from '../spaces/SpaceContext.ts';
import { ArchivedBadge } from '../ui/ArchivedBadge.tsx';
import type { Column } from '../ui/DataTable.tsx';
import { ListPage } from '../ui/ListPage.tsx';
import { Moment } from '../ui/Moment.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { ImportDialog } from './ImportDialog.tsx';
import { createAgent } from './saveAgent.ts';

export function AgentsPage() {
    const navigate = useNavigate();
    const space = useSpace();
    const canConfigure = useCan('configure');
    const { rowCentered, small } = useLayoutStyles();
    const [showsArchived, setShowsArchived] = useState(false);
    const [isImporting, setIsImporting] = useState(false);
    const agents = useQuery(agentsQuery(space.id, showsArchived));
    const models = useQuery(modelsQuery).data;

    const columns: Column<Agent>[] = [
        { label: 'Name', render: (agent) => agent.name },
        {
            label: 'Description',
            render: (agent) => (
                <div className={rowCentered}>
                    <ArchivedBadge archivedAt={agent.archived_at} />
                    {agent.description ?? ''}
                </div>
            ),
        },
        {
            label: 'Model',
            render: ({ model }) => {
                const info = models?.find(({ id }) => id === model.id);
                return (
                    <>
                        {model.id}
                        <div>
                            {info !== undefined && <ProcessingBadge processing={info.processing} />}
                            {models !== undefined && info === undefined && (
                                <span className={small}>not deployed any more</span>
                            )}
                        </div>
                    </>
                );
            },
        },
        { label: 'Version', isNumber: true, render: (agent) => agent.version },
        { label: 'Saved', render: (agent) => <Moment time={agent.updated_at} /> },
    ];

    return (
        <>
            <ListPage
                title="Agents"
                about="What an agent is for, which model it uses and what it can do. Every change is a new version."
                actions={
                    canConfigure && (
                        <>
                            <Button icon={<ArrowImportRegular />} onClick={() => setIsImporting(true)}>
                                Import
                            </Button>
                            <Button appearance="primary" icon={<AddRegular />} onClick={() => navigate('/agents/new')}>
                                New agent
                            </Button>
                        </>
                    )
                }
                query={agents}
                columns={columns}
                rowKey={(agent) => agent.id}
                rowLink={(agent) => `/agents/${agent.id}`}
                rowText={(agent) => `${agent.name} ${agent.description ?? ''} ${agent.model.id} ${agent.id}`}
                empty="There are no agents yet."
                archived={{ isShown: showsArchived, onChange: setShowsArchived }}
            />
            {isImporting && (
                <ImportDialog
                    title="Import an agent"
                    submitLabel="Create agent"
                    submit={(spec) => createAgent(space.id, spec)}
                    onDone={(agent) => navigate(`/agents/${agent.id}`)}
                    onClose={() => setIsImporting(false)}
                />
            )}
        </>
    );
}
