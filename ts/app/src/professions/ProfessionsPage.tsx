import { Button } from '@fluentui/react-components';
import { AddRegular, PlayRegular } from '@fluentui/react-icons';
import { useQuery } from '@tanstack/react-query';
import type { ProfessionSummary } from '@this/switchboard-api/types.ts';
import { useNavigate } from 'react-router';
import { budgetText } from '../budget/budget.ts';
import { modelText } from '../models/words.ts';
import { professionsQuery } from '../queries.ts';
import { useCan, useSpace } from '../spaces/SpaceContext.ts';
import type { Column } from '../ui/DataTable.tsx';
import { ListPage } from '../ui/ListPage.tsx';

export function ProfessionsPage() {
    const navigate = useNavigate();
    const canConfigure = useCan('configure');
    const canRun = useCan('run');
    const columns: Column<ProfessionSummary>[] = [
        { label: 'Name', render: ({ name }) => (canConfigure ? name : <strong>{name}</strong>) },
        { label: 'Description', render: ({ description }) => description },
        { label: 'Model', render: ({ model }) => modelText(model) },
        { label: 'Budget per crew', render: ({ budget }) => (budget ? budgetText(budget) : 'No limit') },
    ];
    if (canConfigure) {
        columns.push({
            label: 'Reachable over MCP',
            render: ({ reachable_over_mcp }) => (reachable_over_mcp ? 'Yes' : 'No'),
        });
    }
    if (canRun || canConfigure) {
        columns.push({
            label: 'Start',
            hasControls: true,
            render: ({ id, name }) => (
                <Button
                    size="small"
                    icon={<PlayRegular />}
                    aria-label={`Start an agent as ${name}`}
                    onClick={() => navigate(`/agents/new?profession=${id}`)}
                >
                    Start
                </Button>
            ),
        });
    }
    return (
        <ListPage
            title="Professions"
            about="What an agent can be: its task, its model, its tools and what it knows. An agent follows its profession, also when that changes."
            actions={
                canConfigure && (
                    <Button appearance="primary" icon={<AddRegular />} onClick={() => navigate('/professions/new')}>
                        New profession
                    </Button>
                )
            }
            query={useQuery(professionsQuery(useSpace().id))}
            columns={columns}
            rowKey={({ id }) => id}
            rowLink={canConfigure ? ({ id }) => `/professions/${id}` : undefined}
            rowText={({ name, description, model }) => `${name} ${description ?? ''} ${model.id}`}
            empty="There are no professions in this workspace yet."
        />
    );
}
