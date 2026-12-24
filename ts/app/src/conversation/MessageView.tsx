import { Badge, makeStyles, mergeClasses, tokens } from '@fluentui/react-components';
import type { Sender } from '@this/switchboard-api/types.ts';
import { CodeBlock } from '../ui/CodeBlock.tsx';
import { Disclosure } from '../ui/Disclosure.tsx';
import { formatMoment } from '../ui/format.ts';
import { Markdown } from '../ui/Markdown.tsx';
import { TextLink } from '../ui/TextLink.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { WebLink } from '../ui/WebLink.tsx';
import { ArtifactView } from './ArtifactView.tsx';
import type { MessageEntry } from './conversation.ts';
import { FileView } from './FileView.tsx';
import { senderName, senderWay } from './words.ts';

const useStyles = makeStyles({
    bubble: {
        alignSelf: 'flex-end',
        maxWidth: '85%',
        boxSizing: 'border-box',
        display: 'flex',
        flexDirection: 'column',
        gap: '8px',
        padding: '10px 14px',
        borderRadius: tokens.borderRadiusXLarge,
        color: tokens.colorNeutralForeground1,
        backgroundColor: tokens.colorNeutralBackground3,
    },
    byPerson: { backgroundColor: tokens.colorBrandBackground2 },
    text: { margin: 0, whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' },
});

function SenderView({ from }: { from: Sender }) {
    const way = senderWay(from);
    return (
        <>
            {from.type === 'agent' ? (
                <TextLink to={`/agents/${from.agent_id}`}>{senderName(from)}</TextLink>
            ) : (
                <strong>{senderName(from)}</strong>
            )}
            {way !== undefined && (
                <>
                    {' · '}
                    <WebLink to={from.type === 'integration' ? from.url : undefined}>{way}</WebLink>
                </>
            )}
        </>
    );
}

const PEOPLE: Sender['type'][] = ['person', 'mcp_client', 'integration'];
/** Agents and Switchboard write Markdown; what people write is shown as they wrote it. */
const WRITES_MARKDOWN: Sender['type'][] = ['agent', 'loop', 'switchboard'];

type Props = { entry: MessageEntry; isUnread: boolean };

/** What someone wrote to the agent: who, on which way, and what came along. */
export function MessageView({ entry, isUnread }: Props) {
    const styles = useStyles();
    const { small, rowCentered } = useLayoutStyles();
    const { from, text, files, artifacts, card } = entry;
    return (
        <div
            className={mergeClasses(styles.bubble, PEOPLE.includes(from.type) && styles.byPerson)}
            title={formatMoment(entry.at)}
        >
            <div className={rowCentered}>
                <span className={small}>
                    <SenderView from={from} />
                </span>
                {isUnread && (
                    <Badge appearance="outline" size="small" color="informative">
                        Not read yet
                    </Badge>
                )}
            </div>
            {text !== '' &&
                (WRITES_MARKDOWN.includes(from.type) ? (
                    <Markdown text={text} />
                ) : (
                    <p className={styles.text}>{text}</p>
                ))}
            {files.map((file) => (
                <FileView key={file.id} file={file} />
            ))}
            {artifacts.map((artifact) => (
                <ArtifactView key={artifact.id} artifact={artifact} />
            ))}
            {card !== undefined && (
                <Disclosure header={<span className={small}>Answered the card</span>}>
                    {() => <CodeBlock text={JSON.stringify(card.data, null, 2)} label="Answer" />}
                </Disclosure>
            )}
        </div>
    );
}
