import { Button, makeStyles, Spinner } from '@fluentui/react-components';
import { useState } from 'react';
import { Markdown } from '../ui/Markdown.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { CallView } from './CallView.tsx';
import type { Conversation, Thread } from './conversation.ts';
import { EntryView } from './EntryView.tsx';

/** How many entries are shown at first, and added on request: long sessions have thousands. */
const PORTION = 150;

const useStyles = makeStyles({
    list: { display: 'flex', flexDirection: 'column', gap: '10px', minWidth: 0 },
    earlier: { alignSelf: 'center' },
    working: { alignSelf: 'flex-start' },
});

/** Everything that happened in one thread, with what its model is writing at the end. */
export function EntryList({ thread, conversation }: { thread: Thread; conversation: Conversation }) {
    const styles = useStyles();
    const { small } = useLayoutStyles();
    const [portions, setPortions] = useState(1);
    const hidden = Math.max(thread.entries.length - portions * PORTION, 0);
    const isThinking =
        thread.isWorking &&
        thread.preview === '' &&
        !conversation.openCalls.some((id) => conversation.calls.get(id)?.thread === thread.id);
    return (
        <div className={styles.list}>
            {hidden > 0 && (
                <Button className={styles.earlier} size="small" onClick={() => setPortions(portions + 1)}>
                    Show earlier entries ({hidden} more)
                </Button>
            )}
            {thread.entries.slice(hidden).map((entry) => {
                const call = entry.kind === 'call' ? conversation.calls.get(entry.id) : undefined;
                return call === undefined ? (
                    <EntryView key={`${entry.kind}-${entry.id}`} entry={entry} />
                ) : (
                    <CallView key={entry.id} call={call} conversation={conversation} />
                );
            })}
            {thread.preview !== '' && <Markdown text={thread.preview} />}
            {isThinking && (
                <Spinner className={styles.working} size="extra-tiny" label={<span className={small}>Thinking</span>} />
            )}
        </div>
    );
}
