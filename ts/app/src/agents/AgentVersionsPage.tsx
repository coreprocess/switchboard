import { Button } from '@fluentui/react-components';
import { HistoryRegular } from '@fluentui/react-icons';
import { useQuery } from '@tanstack/react-query';
import type { Agent } from '@this/switchboard-api/types.ts';
import { useParams, useSearchParams } from 'react-router';
import { agentVersionsQuery } from '../queries.ts';
import { useCan } from '../spaces/SpaceContext.ts';
import { OfSpace } from '../spaces/SpaceProvider.tsx';
import { ConfirmButton } from '../ui/ConfirmButton.tsx';
import { type Column, DataTable } from '../ui/DataTable.tsx';
import { ChoiceField } from '../ui/fields.tsx';
import { formatMoment } from '../ui/format.ts';
import { Loaded } from '../ui/Loaded.tsx';
import { useNotify } from '../ui/notify.tsx';
import { Page } from '../ui/Page.tsx';
import { Section } from '../ui/Section.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { AgentComparison } from './AgentComparison.tsx';
import { changedParts, PART_NAMES } from './agentParts.ts';
import { updateAgent } from './saveAgent.ts';

/** The versions of an agent, newest first, and what changed between two of them. */
function Versions({ versions, latest }: { versions: Agent[]; latest: Agent }) {
    const { row, small } = useLayoutStyles();
    const canRestore = useCan('configure') && !latest.archived_at;
    const notify = useNotify();
    const [params, setParams] = useSearchParams();
    const find = (name: string, fallback: Agent) =>
        versions.find(({ version }) => version === Number(params.get(name))) ?? fallback;
    const after = find('to', latest);
    const before = find('from', versions.find(({ version }) => version === after.version - 1) ?? after);

    const compare = (from: number, to: number) =>
        setParams({ from: String(from), to: String(to) }, { replace: true, preventScrollReset: true });
    const choices = versions.map(({ version }) => ({ value: String(version), label: `Version ${version}` }));

    const columns: Column<Agent>[] = [
        {
            label: 'Version',
            render: ({ version }) => (
                <>
                    {version} {version === latest.version && <span className={small}>newest</span>}
                </>
            ),
        },
        { label: 'Saved', render: ({ updated_at }) => formatMoment(updated_at) },
        {
            label: 'Changed',
            render: (agent) => {
                const previous = versions.find(({ version }) => version === agent.version - 1);
                return previous === undefined
                    ? 'First version'
                    : changedParts(previous, agent)
                          .map((part) => PART_NAMES[part])
                          .join(', ');
            },
        },
        {
            label: 'Actions',
            hasControls: true,
            render: (agent) => (
                <div className={row}>
                    {agent.version > 1 && (
                        <Button size="small" onClick={() => compare(agent.version - 1, agent.version)}>
                            Show changes
                        </Button>
                    )}
                    {canRestore && agent.version !== latest.version && (
                        <ConfirmButton
                            label="Restore as new version"
                            size="small"
                            icon={<HistoryRegular />}
                            question={`Restore version ${agent.version} of “${latest.name}”?`}
                            consequence={`Its definition is saved again as version ${latest.version + 1}. No version is lost.`}
                            action={() => updateAgent(agent.id, latest.version, agent)}
                            onDone={() => {
                                notify(`Restored version ${agent.version}`);
                                setParams({}, { replace: true });
                            }}
                        />
                    )}
                </div>
            ),
        },
    ];

    return (
        <>
            <DataTable label="Versions" rows={versions} columns={columns} rowKey={({ version }) => String(version)} />
            {versions.length > 1 && (
                <Section title="Compare">
                    <div className={row}>
                        <ChoiceField
                            label="From"
                            choices={choices}
                            value={String(before.version)}
                            onChange={(version) => compare(Number(version), after.version)}
                        />
                        <ChoiceField
                            label="To"
                            choices={choices}
                            value={String(after.version)}
                            onChange={(version) => compare(before.version, Number(version))}
                        />
                    </div>
                    <AgentComparison before={before} after={after} />
                </Section>
            )}
        </>
    );
}

export function AgentVersionsPage() {
    const { id = '' } = useParams();
    const query = useQuery(agentVersionsQuery(id));
    return (
        <Loaded query={query}>
            {(versions) => {
                const latest = versions[0];
                return (
                    latest && (
                        <OfSpace spaceId={latest.space_id}>
                            <Page
                                title={`Versions of ${latest.name}`}
                                parent={{ label: latest.name, to: `/agents/${id}` }}
                            >
                                <Versions versions={versions} latest={latest} />
                            </Page>
                        </OfSpace>
                    )
                );
            }}
        </Loaded>
    );
}
