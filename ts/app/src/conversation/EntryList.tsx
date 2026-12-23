import { Button, makeStyles, Spinner } from '@fluentui/react-components';
import { useEffect, useRef, useState } from 'react';
import { Markdown } from '../ui/Markdown.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { CallView, LateResultView } from './CallView.tsx';
import { CardView } from './CardView.tsx';
import type { Conversation, Entry } from './conversation.ts';
import { EntryView } from './EntryView.tsx';
import { MessageView } from './MessageView.tsx';

/** How many entries are shown at first, and added on request: long conversations have thousands. */
const PORTION = 150;

const useStyles = makeStyles({
    list: { display: 'flex', flexDirection: 'column', gap: '10px', minWidth: 0 },
    earlier: { alignSelf: 'center' },
    working: { alignSelf: 'flex-start' },
});

type Props = {
    conversation: Conversation;
    canWrite: boolean;
    /** The call a link leads to. */
    wantedCall?: string;
};

function EntryItem({ entry, conversation, canWrite, wantedCall }: Props & { entry: Entry }) {
    const { calls, cards, unread } = conversation;
    switch (entry.kind) {
        case 'message':
            return <MessageView entry={entry} isUnread={unread.has(entry.id)} />;
        case 'call': {
            const call = calls.get(entry.id);
            return call && <CallView call={call} startsOpen={entry.id === wantedCall} />;
        }
        case 'lateResult': {
            const call = calls.get(entry.callId);
            return call && <LateResultView call={call} />;
        }
        case 'card': {
            const card = cards.get(entry.cardId);
            return card?.changedBy === entry.id ? (
                <CardView id={entry.cardId} card={card} canWrite={canWrite} />
            ) : (
                <EntryView entry={entry} />
            );
        }
        default:
            return <EntryView entry={entry} />;
    }
}

/** Everything that happened, with what the model is writing at the end. */
export function EntryList({ conversation, canWrite, wantedCall }: Props) {
    const styles = useStyles();
    const { small } = useLayoutStyles();
    const { entries, preview, state, openCalls } = conversation;
    const wantedIndex = entries.findIndex(({ id }) => id === wantedCall);
    // decided once: what comes at the end takes nothing away at the beginning, where someone may read or fill in a card
    const [first, setFirst] = useState(() =>
        Math.max(Math.min(entries.length - PORTION, wantedIndex < 0 ? entries.length : wantedIndex), 0)
    );
    const wanted = useRef<HTMLDivElement>(null);
    useEffect(() => wanted.current?.scrollIntoView({ block: 'center' }), []);
    const isThinking = state?.status === 'working' && preview === '' && openCalls.length === 0;
    return (
        <div className={styles.list}>
            {first > 0 && (
                <Button className={styles.earlier} size="small" onClick={() => setFirst(Math.max(first - PORTION, 0))}>
                    Show earlier entries ({first} more)
                </Button>
            )}
            {entries.slice(first).map((entry) => {
                const item = (
                    <EntryItem
                        key={entry.id}
                        entry={entry}
                        conversation={conversation}
                        canWrite={canWrite}
                        wantedCall={wantedCall}
                    />
                );
                return entry.id === wantedCall ? (
                    <div key={entry.id} ref={wanted}>
                        {item}
                    </div>
                ) : (
                    item
                );
            })}
            {preview !== '' && <Markdown text={preview} />}
            {isThinking && (
                <Spinner className={styles.working} size="extra-tiny" label={<span className={small}>Thinking</span>} />
            )}
        </div>
    );
}
