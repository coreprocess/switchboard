import {
    Button,
    MessageBar,
    MessageBarBody,
    makeStyles,
    mergeClasses,
    Spinner,
    tokens,
} from '@fluentui/react-components';
import { ArrowDownRegular } from '@fluentui/react-icons';
import { useQuery } from '@tanstack/react-query';
import { isNotFound } from '@this/switchboard-api/error.ts';
import type { Agent, AgentStatus } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { useSearchParams } from 'react-router';
import { Approvals } from '../conversation/Approvals.tsx';
import { waitingCalls } from '../conversation/conversation.ts';
import { EntryList } from '../conversation/EntryList.tsx';
import type { LiveConversation } from '../conversation/useConversation.ts';
import { useStickToEnd } from '../conversation/useStickToEnd.ts';
import { Composer } from '../message/Composer.tsx';
import { crewQuery } from '../queries.ts';
import { useCanWrite } from '../spaces/SpaceContext.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { TextLink } from '../ui/TextLink.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { canBeStopped, descendantsOf, findBranch, toTree } from './crewTree.ts';

const useStyles = makeStyles({
    talk: { position: 'relative', display: 'flex', flexDirection: 'column', minHeight: 0, minWidth: 0 },
    top: {
        display: 'flex',
        flexDirection: 'column',
        gap: '8px',
        padding: '12px 24px',
        // nothing waits
        ':empty': { display: 'none' },
        borderBottom: `1px solid ${tokens.colorNeutralStroke2}`,
        backgroundColor: tokens.colorNeutralBackground2,
    },
    log: { flex: 1, minHeight: 0, overflowY: 'auto', padding: '20px 24px' },
    column: { maxWidth: '860px', margin: '0 auto', width: '100%', boxSizing: 'border-box' },
    foot: { padding: '8px 24px 16px', display: 'flex', flexDirection: 'column', gap: '8px' },
    latest: { position: 'absolute', top: '-40px', left: '50%', transform: 'translateX(-50%)' },
    footFrame: { position: 'relative' },
});

/** Names the other agents of the crew that wait for somebody. */
function WaitingElsewhere({ agent }: { agent: Agent }) {
    const crew = useQuery(crewQuery(agent.crew_id)).data;
    const waiting = (crew?.agents ?? []).filter(
        ({ id, waiting_approvals }) => id !== agent.id && waiting_approvals > 0
    );
    if (waiting.length === 0) {
        return null;
    }
    return (
        <MessageBar intent="warning" layout="multiline">
            <MessageBarBody>
                Others of the crew wait for an approval:{' '}
                {waiting.map(({ id, name }, index) => (
                    <span key={id}>
                        {index > 0 && ', '}
                        <TextLink to={`/agents/${id}`}>{name}</TextLink>
                    </span>
                ))}
            </MessageBarBody>
        </MessageBar>
    );
}

/** Whether something goes on below the agent: stopping it stops everyone there, too. */
function useIsBusyBelow({ id, crew_id }: Agent): boolean {
    const crew = useQuery(crewQuery(crew_id)).data;
    const tree = crew && toTree(crew);
    const branch = tree && findBranch(tree, id);
    return branch !== undefined && descendantsOf(branch).some(canBeStopped);
}

/** What was said and done, once the log is complete. */
function Log({ live, canWrite, wantedCall }: { live: LiveConversation; canWrite: boolean; wantedCall?: string }) {
    const styles = useStyles();
    const { small } = useLayoutStyles();
    const { conversation } = live;
    // where the page begins is decided once: a call that is decided later does not move it
    const [pastCall] = useState(() => {
        const isPast = conversation.calls.has(wantedCall ?? '') && !conversation.openCalls.includes(wantedCall ?? '');
        return isPast ? wantedCall : undefined;
    });
    const { element, onScroll, isAtEnd, scrollToEnd } = useStickToEnd<HTMLDivElement>(
        conversation,
        pastCall === undefined
    );
    return (
        <>
            <div
                ref={element}
                className={styles.log}
                onScroll={onScroll}
                tabIndex={0}
                role="log"
                aria-label="Conversation"
                aria-live="off"
            >
                <div className={styles.column}>
                    {conversation.entries.length === 0 ? (
                        <p className={small}>Nothing happened yet.</p>
                    ) : (
                        <EntryList conversation={conversation} canWrite={canWrite} wantedCall={pastCall} />
                    )}
                </div>
            </div>
            {!isAtEnd && (
                <div className={styles.footFrame}>
                    <Button className={styles.latest} size="small" icon={<ArrowDownRegular />} onClick={scrollToEnd}>
                        Latest
                    </Button>
                </div>
            )}
        </>
    );
}

type FootProps = {
    agent: Agent;
    isDeleted: boolean;
    canWrite: boolean;
    status: AgentStatus;
    canStop: boolean;
};

/** Where to write to the agent, or why that is not possible. */
function Foot({ agent, isDeleted, canWrite, status, canStop }: FootProps) {
    const { small } = useLayoutStyles();
    if (isDeleted) {
        return (
            <MessageBar intent="warning" layout="multiline">
                <MessageBarBody>
                    This agent was deleted. <TextLink to="/agents">Go to the agents</TextLink>
                </MessageBarBody>
            </MessageBar>
        );
    }
    if (!canWrite) {
        return <p className={small}>Somebody else started this agent. You can read it, but not write to it.</p>;
    }
    return <Composer agentId={agent.id} crewId={agent.crew_id} status={status} canStop={canStop} />;
}

/** The conversation with an agent: what waits for a decision, what happened, and where to write. */
export function Talk({ agent, live }: { agent: Agent; live: LiveConversation }) {
    const styles = useStyles();
    const { column } = useLayoutStyles();
    const { conversation, isLoaded, connection, error } = live;
    const canWrite = useCanWrite(agent);
    const wantedCall = useSearchParams()[0].get('call') ?? undefined;
    const isDeleted = isNotFound(error);
    const waiting = isDeleted ? [] : waitingCalls(conversation);
    const status = conversation.state?.status ?? agent.status;
    const isBusyBelow = useIsBusyBelow(agent);
    const canStop = isBusyBelow || conversation.openCalls.length > 0 || canBeStopped({ ...agent, status });
    return (
        <div className={styles.talk}>
            <div className={styles.top}>
                <Approvals calls={waiting} canDecide={canWrite} wantedCall={wantedCall} />
                <WaitingElsewhere agent={agent} />
            </div>
            {isLoaded ? (
                <Log live={live} canWrite={canWrite && !isDeleted} wantedCall={wantedCall} />
            ) : (
                <div className={styles.log}>
                    {error === undefined && (
                        <Spinner
                            label={conversation.lastSeq > 0 ? `${conversation.lastSeq} events loaded` : 'Loading'}
                        />
                    )}
                </div>
            )}
            <div className={mergeClasses(column, styles.foot, styles.column)}>
                {!isDeleted && <ErrorMessage error={error} title="The agent cannot be followed" />}
                {connection === 'lost' && error === undefined && (
                    <MessageBar intent="warning">
                        <MessageBarBody>The connection is lost; trying again.</MessageBarBody>
                    </MessageBar>
                )}
                <Foot agent={agent} isDeleted={isDeleted} canWrite={canWrite} status={status} canStop={canStop} />
            </div>
        </div>
    );
}
