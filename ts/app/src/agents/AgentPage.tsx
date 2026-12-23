import {
    Badge,
    Button,
    DrawerBody,
    DrawerHeader,
    DrawerHeaderTitle,
    makeStyles,
    OverlayDrawer,
    Subtitle1,
    tokens,
} from '@fluentui/react-components';
import { DismissRegular, InfoRegular, SettingsRegular } from '@fluentui/react-icons';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { isNotFound } from '@this/switchboard-api/error.ts';
import type { Agent } from '@this/switchboard-api/types.ts';
import { useEffect, useState } from 'react';
import { useNavigate, useParams } from 'react-router';
import { AgentIdContext } from '../conversation/AgentContext.ts';
import { useConversation } from '../conversation/useConversation.ts';
import { agentQuery, crewQuery } from '../queries.ts';
import { useCan, useCanDelete } from '../spaces/SpaceContext.ts';
import { OfSpace } from '../spaces/SpaceProvider.tsx';
import { Loaded } from '../ui/Loaded.tsx';
import { TextLink } from '../ui/TextLink.tsx';
import { AgentAside } from './AgentAside.tsx';
import { DeleteAgentButton } from './DeleteAgentButton.tsx';
import { StatusBadge } from './StatusBadge.tsx';
import { Talk } from './Talk.tsx';

const NARROW = '@media (max-width: 1150px)';
const WIDE = '@media (min-width: 1151px)';

const useStyles = makeStyles({
    page: {
        height: '100%',
        display: 'grid',
        gridTemplateColumns: 'minmax(0, 1fr) 340px',
        gridTemplateRows: 'auto minmax(0, 1fr)',
        [NARROW]: { gridTemplateColumns: 'minmax(0, 1fr)' },
    },
    header: {
        gridColumn: '1 / -1',
        display: 'flex',
        flexWrap: 'wrap',
        alignItems: 'center',
        gap: '8px 12px',
        padding: '12px 24px',
        borderBottom: `1px solid ${tokens.colorNeutralStroke2}`,
        backgroundColor: tokens.colorNeutralBackground1,
    },
    title: { margin: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' },
    titles: { flex: '1 1 240px', minWidth: 0, display: 'flex', alignItems: 'center', gap: '10px' },
    details: {
        overflowY: 'auto',
        padding: '20px',
        borderLeft: `1px solid ${tokens.colorNeutralStroke2}`,
        backgroundColor: tokens.colorNeutralBackground1,
        [NARROW]: { display: 'none' },
    },
    detailsButton: { [WIDE]: { display: 'none' } },
});

function AgentView({ agent }: { agent: Agent }) {
    const styles = useStyles();
    const navigate = useNavigate();
    const queries = useQueryClient();
    const canConfigure = useCan('configure');
    const canDelete = useCanDelete(agent);
    const live = useConversation(agent.id);
    const [isShowingDetails, setIsShowingDetails] = useState(false);
    const { state, turn, openCalls, calls, entries } = live.conversation;
    const running = openCalls.filter((id) => calls.get(id)?.state === 'running');
    const shown = { ...(state ?? agent), running_calls: live.isLoaded ? running.length : agent.running_calls };
    const isDeleted = isNotFound(live.error);

    // what the server knows about the agent and its crew changes with every step: its state, its cost, its subagents
    const progress = `${shown.status} ${turn.requests} ${openCalls.length}`;
    useEffect(() => {
        if (live.isLoaded && progress !== '') {
            queries.invalidateQueries({ queryKey: agentQuery(agent.id).queryKey });
            queries.invalidateQueries({ queryKey: crewQuery(agent.crew_id).queryKey });
        }
    }, [queries, agent.id, agent.crew_id, live.isLoaded, progress]);

    const lastModel = entries.findLast((entry) => entry.kind === 'request')?.model;
    const aside = <AgentAside agent={agent} lastModel={lastModel} />;
    return (
        <div className={styles.page}>
            <title>{`${agent.name} – Switchboard`}</title>
            <header className={styles.header}>
                <TextLink to="/agents">Agents</TextLink>
                <div className={styles.titles}>
                    <Subtitle1 as="h1" className={styles.title} title={agent.name}>
                        {agent.name}
                    </Subtitle1>
                    {isDeleted ? (
                        <Badge appearance="tint" color="danger">
                            Deleted
                        </Badge>
                    ) : (
                        <StatusBadge agent={shown} />
                    )}
                </div>
                {!isDeleted && (
                    <Button
                        className={styles.detailsButton}
                        icon={<InfoRegular />}
                        onClick={() => setIsShowingDetails(true)}
                    >
                        Details
                    </Button>
                )}
                {canConfigure && !isDeleted && (
                    <Button icon={<SettingsRegular />} onClick={() => navigate(`/agents/${agent.id}/setup`)}>
                        Setup
                    </Button>
                )}
                {canDelete && !isDeleted && <DeleteAgentButton agent={agent} />}
            </header>
            <Talk agent={agent} live={live} />
            {!isDeleted && (
                <aside className={styles.details} aria-label="Details">
                    {aside}
                </aside>
            )}
            <OverlayDrawer
                position="end"
                open={isShowingDetails && !isDeleted}
                onOpenChange={(_, data) => setIsShowingDetails(data.open)}
            >
                <DrawerHeader>
                    <DrawerHeaderTitle
                        action={
                            <Button
                                appearance="subtle"
                                icon={<DismissRegular />}
                                aria-label="Close"
                                onClick={() => setIsShowingDetails(false)}
                            />
                        }
                    >
                        Details
                    </DrawerHeaderTitle>
                </DrawerHeader>
                <DrawerBody>{aside}</DrawerBody>
            </OverlayDrawer>
        </div>
    );
}

export function AgentPage() {
    const { id = '' } = useParams();
    return (
        <Loaded query={useQuery(agentQuery(id))} parent={{ label: 'Agents', to: '/agents' }}>
            {(agent) => (
                <OfSpace spaceId={agent.space_id}>
                    <AgentIdContext value={agent.id}>
                        <AgentView key={agent.id} agent={agent} />
                    </AgentIdContext>
                </OfSpace>
            )}
        </Loaded>
    );
}
