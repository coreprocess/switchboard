import {
    Button,
    DrawerBody,
    DrawerHeader,
    DrawerHeaderTitle,
    MessageBar,
    MessageBarBody,
    makeStyles,
    mergeClasses,
    OverlayDrawer,
    Spinner,
    Subtitle1,
    tokens,
} from '@fluentui/react-components';
import { ArchiveRegular, ArrowDownRegular, DeleteRegular, DismissRegular, InfoRegular } from '@fluentui/react-icons';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { Session } from '@this/switchboard-api/types.ts';
import { useEffect, useState } from 'react';
import { useNavigate, useParams } from 'react-router';
import { api } from '../api.ts';
import { sessionQuery } from '../queries.ts';
import { useCan, useCanContinue } from '../spaces/SpaceContext.ts';
import { OfSpace } from '../spaces/SpaceProvider.tsx';
import { ConfirmButton } from '../ui/ConfirmButton.tsx';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { Loaded } from '../ui/Loaded.tsx';
import { TextLink } from '../ui/TextLink.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { Composer } from './Composer.tsx';
import { MAIN } from './conversation.ts';
import { EntryList } from './EntryList.tsx';
import { SessionIdContext } from './SessionContext.ts';
import { SessionDetails } from './SessionDetails.tsx';
import { StatusBadge } from './StatusBadge.tsx';
import { type LiveConversation, useConversation } from './useConversation.ts';
import { useStickToEnd } from './useStickToEnd.ts';
import { WaitingCalls } from './WaitingCalls.tsx';

const NARROW = '@media (max-width: 1150px)';
const WIDE = '@media (min-width: 1151px)';

const useStyles = makeStyles({
    page: {
        height: '100%',
        display: 'grid',
        gridTemplateColumns: 'minmax(0, 1fr) 300px',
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
    talk: { position: 'relative', display: 'flex', flexDirection: 'column', minHeight: 0, minWidth: 0 },
    log: { flex: 1, minHeight: 0, overflowY: 'auto', padding: '20px 24px' },
    column: { maxWidth: '860px', margin: '0 auto', width: '100%', boxSizing: 'border-box' },
    foot: { padding: '8px 24px 16px', display: 'flex', flexDirection: 'column', gap: '8px' },
    latest: { position: 'absolute', top: '-40px', left: '50%', transform: 'translateX(-50%)' },
    footFrame: { position: 'relative' },
});

function SessionActions({ session, isWorking }: { session: Session; isWorking: boolean }) {
    const navigate = useNavigate();
    const canContinue = useCanContinue(session);
    const canConfigure = useCan('configure');
    const params = { path: { id: session.id } };
    const name = session.title ?? session.agent.name;
    return (
        <>
            {canContinue && !session.archived_at && (
                <ConfirmButton
                    label="End session"
                    icon={<ArchiveRegular />}
                    disabled={isWorking}
                    question={`End the session “${name}”?`}
                    consequence="Its sandbox is deleted and nobody can write to it any more. The conversation stays readable."
                    action={() => answer(api.POST('/v1/sessions/{id}/archive', { params }))}
                />
            )}
            {canConfigure && (
                <ConfirmButton
                    label="Delete"
                    icon={<DeleteRegular />}
                    question={`Delete the session “${name}”?`}
                    consequence="The session and its whole conversation are removed for good."
                    action={() => answer(api.DELETE('/v1/sessions/{id}', { params }))}
                    onDone={() => navigate('/sessions')}
                />
            )}
        </>
    );
}

function Talk({ session, live }: { session: Session; live: LiveConversation }) {
    const styles = useStyles();
    const { small } = useLayoutStyles();
    const { conversation, isLoaded, connection, error } = live;
    const canContinue = useCanContinue(session);
    const { element, onScroll, isAtEnd, scrollToEnd } = useStickToEnd<HTMLDivElement>(conversation);
    const main = conversation.threads.get(MAIN);
    const isOver = conversation.status === 'terminated' || Boolean(session.archived_at);
    const thread = main && { ...main, isWorking: conversation.status === 'running' };
    return (
        <div className={styles.talk}>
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
                    {!isLoaded && error === undefined ? (
                        <Spinner
                            label={conversation.lastSeq > 0 ? `${conversation.lastSeq} events loaded` : 'Loading'}
                        />
                    ) : (
                        thread && <EntryList thread={thread} conversation={conversation} />
                    )}
                    {isLoaded && thread?.entries.length === 0 && conversation.queued.length === 0 && (
                        <p className={small}>The session waits for its first message.</p>
                    )}
                </div>
            </div>
            <div className={styles.footFrame}>
                {!isAtEnd && (
                    <Button className={styles.latest} size="small" icon={<ArrowDownRegular />} onClick={scrollToEnd}>
                        Latest
                    </Button>
                )}
                <div className={mergeClasses(styles.foot, styles.column)}>
                    <ErrorMessage error={error} title="The session cannot be followed" />
                    {connection === 'lost' && error === undefined && (
                        <MessageBar intent="warning">
                            <MessageBarBody>The connection is lost; trying again.</MessageBarBody>
                        </MessageBar>
                    )}
                    {isOver && <p className={small}>This session has ended. You can read it, but not go on with it.</p>}
                    {!isOver && !canContinue && (
                        <p className={small}>
                            Somebody else started this session. You can read it, but not write to it.
                        </p>
                    )}
                    {!isOver && canContinue && (
                        <>
                            <WaitingCalls
                                sessionId={session.id}
                                agentName={session.agent.name}
                                conversation={conversation}
                            />
                            <Composer sessionId={session.id} conversation={conversation} />
                        </>
                    )}
                </div>
            </div>
        </div>
    );
}

function SessionView({ session }: { session: Session }) {
    const styles = useStyles();
    const queryClient = useQueryClient();
    const live = useConversation(session.id);
    const [isShowingDetails, setIsShowingDetails] = useState(false);
    const { status, stopReason, turn } = live.conversation;

    // cost and state of the session itself change with every request to a model
    useEffect(() => {
        if (live.isLoaded && (turn.requests > 0 || status !== 'running')) {
            queryClient.invalidateQueries({ queryKey: sessionQuery(session.id).queryKey });
        }
    }, [queryClient, session.id, live.isLoaded, status, turn.requests]);

    const title = session.title ?? session.agent.name;
    return (
        <div className={styles.page}>
            <title>{`${title} – Switchboard`}</title>
            <header className={styles.header}>
                <TextLink to="/sessions">Sessions</TextLink>
                <div className={styles.titles}>
                    <Subtitle1 as="h1" className={styles.title} title={title}>
                        {title}
                    </Subtitle1>
                    {live.isLoaded && <StatusBadge status={status} stopReason={stopReason} />}
                </div>
                <Button
                    className={styles.detailsButton}
                    icon={<InfoRegular />}
                    onClick={() => setIsShowingDetails(true)}
                >
                    Details
                </Button>
                <SessionActions session={session} isWorking={status === 'running'} />
            </header>
            <Talk session={session} live={live} />
            <aside className={styles.details} aria-label="Details">
                <SessionDetails session={session} />
            </aside>
            <OverlayDrawer
                position="end"
                open={isShowingDetails}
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
                <DrawerBody>
                    <SessionDetails session={session} />
                </DrawerBody>
            </OverlayDrawer>
        </div>
    );
}

export function SessionPage() {
    const { id = '' } = useParams();
    const query = useQuery(sessionQuery(id));
    return (
        <Loaded query={query}>
            {(session) => (
                <OfSpace spaceId={session.space_id}>
                    <SessionIdContext value={session.id}>
                        <SessionView key={session.id} session={session} />
                    </SessionIdContext>
                </OfSpace>
            )}
        </Loaded>
    );
}
