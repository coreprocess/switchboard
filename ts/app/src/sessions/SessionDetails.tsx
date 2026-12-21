import { makeStyles, ProgressBar } from '@fluentui/react-components';
import { useQuery } from '@tanstack/react-query';
import type { Resource, Session } from '@this/switchboard-api/types.ts';
import { deploymentsQuery, environmentsQuery, memoryStoresQuery, vaultsQuery } from '../queries.ts';
import { useCan, useSpace } from '../spaces/SpaceContext.ts';
import { CopyableId } from '../ui/CopyableId.tsx';
import { Facts } from '../ui/Facts.tsx';
import { formatCompact, formatCount, formatMoment, formatUsd, inputTokens } from '../ui/format.ts';
import { TextLink } from '../ui/TextLink.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';

const ALMOST = 0.8;

const useStyles = makeStyles({
    links: { display: 'flex', flexDirection: 'column', gap: '4px' },
    bar: { marginTop: '6px' },
});

type Named = { id: string; name: string };

function nameOf(things: Named[] | undefined, id: string) {
    return things?.find((thing) => thing.id === id)?.name ?? id;
}

function Budget({ session }: { session: Session }) {
    const styles = useStyles();
    const { list_cost_usd: cost } = session.usage;
    const limit = session.budget?.max_list_cost_usd;
    if (limit === undefined) {
        return <>{formatUsd(cost)}, no budget</>;
    }
    return (
        <>
            {formatUsd(cost)} of {formatUsd(limit)}
            <ProgressBar
                className={styles.bar}
                aria-label="Share of the budget that is used"
                value={Math.min(cost / limit, 1)}
                color={cost >= limit ? 'error' : cost >= limit * ALMOST ? 'warning' : 'brand'}
            />
        </>
    );
}

function Tokens({ session }: { session: Session }) {
    const { small } = useLayoutStyles();
    const { usage } = session;
    return (
        <>
            <span title={formatCount(inputTokens(usage))}>{formatCompact(inputTokens(usage))}</span> in,{' '}
            <span title={formatCount(usage.output_tokens)}>{formatCompact(usage.output_tokens)}</span> out
            {usage.cache_read_input_tokens > 0 && (
                <div className={small}>
                    {formatCompact(usage.cache_read_input_tokens)} of the input came from the cache
                </div>
            )}
        </>
    );
}

function ResourceView({ resource, stores }: { resource: Resource; stores: Named[] | undefined }) {
    if (resource.type === 'file') {
        return <span>File {resource.mount_path ?? resource.file_id}</span>;
    }
    return (
        <span>
            <TextLink to={`/memory/${resource.memory_store_id}`}>{nameOf(stores, resource.memory_store_id)}</TextLink>
            {resource.access === 'read_only' && ', read only'}
        </span>
    );
}

/** What the session runs with, and what it has used so far. */
export function SessionDetails({ session }: { session: Session }) {
    const styles = useStyles();
    const space = useSpace();
    // how the session is set up is shown to who may configure the workspace; the server leaves it out for others
    const canConfigure = useCan('configure');
    const setUp = { enabled: canConfigure };
    const deployments = useQuery(deploymentsQuery(space.id, true)).data;
    const environments = useQuery({ ...environmentsQuery(space.id, true), ...setUp }).data;
    const vaults = useQuery({ ...vaultsQuery(space.id, true), ...setUp }).data?.map(({ id, display_name: name }) => ({
        id,
        name,
    }));
    const stores = useQuery({ ...memoryStoresQuery(space.id, true), ...setUp }).data;
    const { agent, deployment_id: deploymentId, metadata } = session;
    const effort = agent.model.effort;
    return (
        <Facts
            facts={[
                {
                    label: 'Agent',
                    value: (
                        <>
                            {agent.id && canConfigure ? (
                                <TextLink to={`/agents/${agent.id}`}>{agent.name}</TextLink>
                            ) : (
                                agent.name
                            )}
                            {agent.version && `, version ${agent.version}`}
                        </>
                    ),
                },
                { label: 'Model', value: effort ? `${agent.model.id}, effort ${effort}` : agent.model.id },
                { label: 'Cost at list prices', value: <Budget session={session} /> },
                { label: 'Tokens', value: <Tokens session={session} /> },
                deploymentId
                    ? {
                          label: 'Deployment',
                          value: (
                              <TextLink to={`/deployments/${deploymentId}`}>
                                  {nameOf(deployments, deploymentId)}
                              </TextLink>
                          ),
                      }
                    : undefined,
                canConfigure && {
                    label: 'Environment',
                    value: (
                        <TextLink to={`/environments/${session.environment_id}`}>
                            {nameOf(environments, session.environment_id)}
                        </TextLink>
                    ),
                },
                canConfigure && {
                    label: 'Vaults',
                    value:
                        session.vault_ids.length === 0 ? (
                            'None'
                        ) : (
                            <div className={styles.links}>
                                {session.vault_ids.map((id) => (
                                    <TextLink key={id} to={`/vaults/${id}`}>
                                        {nameOf(vaults, id)}
                                    </TextLink>
                                ))}
                            </div>
                        ),
                },
                canConfigure && {
                    label: 'Memory and files',
                    value:
                        session.resources.length === 0 ? (
                            'None'
                        ) : (
                            <div className={styles.links}>
                                {session.resources.map((resource) => (
                                    <ResourceView
                                        key={resource.type === 'file' ? resource.file_id : resource.memory_store_id}
                                        resource={resource}
                                        stores={stores}
                                    />
                                ))}
                            </div>
                        ),
                },
                metadata.created_by ? { label: 'Started by', value: metadata.created_by } : undefined,
                { label: 'Started', value: formatMoment(session.created_at) },
                { label: 'Session ID', value: <CopyableId id={session.id} /> },
            ]}
        />
    );
}
