import { Badge, Button, makeStyles, Select, Switch } from '@fluentui/react-components';
import { AddRegular } from '@fluentui/react-icons';
import { keepPreviousData, useInfiniteQuery, useQuery } from '@tanstack/react-query';
import type { SessionStatus, SessionSummary } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { useSearchParams } from 'react-router';
import { agentsQuery, deploymentsQuery, type SessionFilter, sessionsQuery } from '../queries.ts';
import { useCan, useSpace } from '../spaces/SpaceContext.ts';
import { type Column, DataTable } from '../ui/DataTable.tsx';
import { EmptyNote } from '../ui/EmptyNote.tsx';
import type { Choice } from '../ui/fields.tsx';
import { formatCompact, formatCount, formatUsd, inputTokens } from '../ui/format.ts';
import { Loaded } from '../ui/Loaded.tsx';
import { Moment } from '../ui/Moment.tsx';
import { Page } from '../ui/Page.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { StartSessionDialog } from './StartSessionDialog.tsx';
import { StatusBadge } from './StatusBadge.tsx';

const STATUSES: Choice<SessionStatus>[] = [
    { value: 'running', label: 'Working' },
    { value: 'idle', label: 'Idle' },
    { value: 'terminated', label: 'Ended' },
];

const useStyles = makeStyles({
    filter: { width: '200px' },
    more: { alignSelf: 'center' },
});

function FilterChoice(props: {
    label: string;
    value: string;
    choices: Choice<string>[];
    onChange: (value: string) => void;
}) {
    const { label, value, choices, onChange } = props;
    const styles = useStyles();
    return (
        <Select
            className={styles.filter}
            aria-label={`Filter by ${label}`}
            value={value}
            onChange={(event) => onChange(event.target.value)}
        >
            <option value="">Any {label}</option>
            {choices.map((choice) => (
                <option key={choice.value} value={choice.value}>
                    {choice.label}
                </option>
            ))}
        </Select>
    );
}

const toChoice = ({ id, name, archived_at }: { id: string; name: string; archived_at?: string | null }) => ({
    value: id,
    label: archived_at ? `${name} (archived)` : name,
});

export function SessionsPage() {
    const styles = useStyles();
    const { rowCentered, small } = useLayoutStyles();
    const [params, setParams] = useSearchParams();
    const [isStarting, setIsStarting] = useState(false);
    const space = useSpace();
    const canConfigure = useCan('configure');
    const canRun = useCan('run');
    const filter: SessionFilter = {
        space_id: space.id,
        status: STATUSES.find(({ value }) => value === params.get('status'))?.value,
        agent_id: params.get('agent') || undefined,
        deployment_id: params.get('deployment') || undefined,
        include_archived: params.get('archived') === 'true',
    };
    const isFiltered = [filter.status, filter.agent_id, filter.deployment_id].some((value) => value !== undefined);
    const sessions = useInfiniteQuery({ ...sessionsQuery(filter), placeholderData: keepPreviousData });
    // the agents are listed for who may configure the workspace
    const agents = useQuery({ ...agentsQuery(space.id, true), enabled: canConfigure }).data ?? [];
    const deployments = useQuery(deploymentsQuery(space.id, true)).data ?? [];

    const change = (name: string, value: string) =>
        setParams(
            (before) => {
                const next = new URLSearchParams(before);
                next.delete(name);
                if (value !== '') {
                    next.set(name, value);
                }
                return next;
            },
            { replace: true }
        );

    const columns: Column<SessionSummary>[] = [
        { label: 'Session', render: (session) => session.title ?? session.agent_name },
        {
            label: 'Status',
            render: (session) => (
                <div className={rowCentered}>
                    <StatusBadge status={session.status} stopReason={session.stop_reason} />
                    {session.archived_at && session.status !== 'terminated' && (
                        <Badge appearance="outline">Archived</Badge>
                    )}
                </div>
            ),
        },
        {
            label: 'Agent',
            render: (session) => (
                <>
                    {session.agent_name}
                    <div className={small}>{session.model}</div>
                </>
            ),
        },
        {
            label: 'Deployment',
            render: (session) => deployments.find(({ id }) => id === session.deployment_id)?.name ?? '–',
        },
        { label: 'Started by', render: (session) => session.metadata.created_by ?? '–' },
        { label: 'Started', render: (session) => <Moment time={session.created_at} /> },
        {
            label: 'Tokens in / out',
            isNumber: true,
            render: ({ usage }) => (
                <span title={`${formatCount(inputTokens(usage))} / ${formatCount(usage.output_tokens)}`}>
                    {formatCompact(inputTokens(usage))} / {formatCompact(usage.output_tokens)}
                </span>
            ),
        },
        { label: 'Cost', isNumber: true, render: ({ usage }) => formatUsd(usage.list_cost_usd) },
    ];

    return (
        <Page
            title="Sessions"
            about="Every run of an agent: follow it, write to it, or stop it."
            actions={
                canRun && (
                    <Button appearance="primary" icon={<AddRegular />} onClick={() => setIsStarting(true)}>
                        Start session
                    </Button>
                )
            }
        >
            <div className={rowCentered}>
                <FilterChoice
                    label="status"
                    value={filter.status ?? ''}
                    choices={STATUSES}
                    onChange={(value) => change('status', value)}
                />
                {canConfigure && (
                    <FilterChoice
                        label="agent"
                        value={filter.agent_id ?? ''}
                        choices={agents.map(toChoice)}
                        onChange={(value) => change('agent', value)}
                    />
                )}
                <FilterChoice
                    label="deployment"
                    value={filter.deployment_id ?? ''}
                    choices={deployments.map(toChoice)}
                    onChange={(value) => change('deployment', value)}
                />
                <Switch
                    label="Show archived"
                    checked={filter.include_archived}
                    onChange={(_, data) => change('archived', data.checked ? 'true' : '')}
                />
            </div>
            <Loaded query={sessions}>
                {({ pages }) => {
                    const rows = pages.flatMap((page) => page.data);
                    if (rows.length === 0) {
                        return (
                            <EmptyNote>{isFiltered ? 'No session matches.' : 'There are no sessions yet.'}</EmptyNote>
                        );
                    }
                    return (
                        <DataTable
                            label="Sessions"
                            rows={rows}
                            columns={columns}
                            rowKey={(session) => session.id}
                            rowLink={(session) => `/sessions/${session.id}`}
                        />
                    );
                }}
            </Loaded>
            {sessions.hasNextPage && (
                <Button
                    className={styles.more}
                    disabled={sessions.isFetchingNextPage}
                    onClick={() => sessions.fetchNextPage()}
                >
                    Show older sessions
                </Button>
            )}
            {isStarting && (
                <StartSessionDialog deploymentId={filter.deployment_id} onClose={() => setIsStarting(false)} />
            )}
        </Page>
    );
}
