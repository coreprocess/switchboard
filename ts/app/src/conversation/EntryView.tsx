import {
    MessageBar,
    MessageBarBody,
    MessageBarTitle,
    makeStyles,
    mergeClasses,
    tokens,
} from '@fluentui/react-components';
import type { Usage } from '@this/switchboard-api/types.ts';
import { memo, type ReactNode } from 'react';
import { Disclosure } from '../ui/Disclosure.tsx';
import { formatCompact, formatDuration, formatMoment, formatUsd, inputTokens } from '../ui/format.ts';
import { Markdown } from '../ui/Markdown.tsx';
import { TextLink } from '../ui/TextLink.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import type { Entry, MessageEntry, Turn } from './conversation.ts';
import { FileView } from './FileView.tsx';
import { problemLook } from './words.ts';

const useStyles = makeStyles({
    text: { padding: '2px 0' },
    file: { display: 'flex', flexDirection: 'column', gap: '8px' },
    divider: {
        display: 'flex',
        alignItems: 'center',
        gap: '12px',
        padding: '6px 0',
        textAlign: 'center',
        '::before': { content: '""', flex: 1, borderTop: `1px solid ${tokens.colorNeutralStroke2}` },
        '::after': { content: '""', flex: 1, borderTop: `1px solid ${tokens.colorNeutralStroke2}` },
    },
    changes: { margin: 0, paddingLeft: '20px' },
});

function Divider({ at, children }: { at: string; children: ReactNode }) {
    const styles = useStyles();
    const { small } = useLayoutStyles();
    return (
        <div className={mergeClasses(small, styles.divider)} title={formatMoment(at)}>
            <span>{children}</span>
        </div>
    );
}

function restText(at: string, isStopped: boolean, turn: Turn): string {
    const parts = [
        isStopped ? 'Someone stopped the agent' : 'The agent sleeps',
        turn.startedAt === '' ? undefined : `worked ${formatDuration(Date.parse(at) - Date.parse(turn.startedAt))}`,
        turn.requests === 1 ? '1 model request' : `${turn.requests} model requests`,
        turn.costUsd > 0 ? formatUsd(turn.costUsd) : undefined,
    ];
    return parts.filter((part) => part !== undefined).join(' · ');
}

function requestText(model: string, usage: Usage, durationMs: number): string {
    const cached = usage.cache_read_input_tokens;
    const parts = [
        model,
        formatDuration(durationMs),
        `${formatCompact(inputTokens(usage))} tokens in${cached > 0 ? ` (${formatCompact(cached)} cached)` : ''}`,
        `${formatCompact(usage.output_tokens)} out`,
        usage.list_cost_usd > 0 ? formatUsd(usage.list_cost_usd) : undefined,
    ];
    return parts.filter((part) => part !== undefined).join(' · ');
}

function Notice({ intent, title, children }: { intent: 'warning' | 'error'; title: string; children: ReactNode }) {
    return (
        <MessageBar intent={intent} layout="multiline">
            <MessageBarBody>
                <MessageBarTitle>{title}</MessageBarTitle> {children}
            </MessageBarBody>
        </MessageBar>
    );
}

/** What stands for itself; messages and calls have views of their own, and so has a card where it stands now. */
type SimpleEntry = Exclude<Entry, MessageEntry | { kind: 'call' | 'lateResult' }>;

export const EntryView = memo(function EntryView({ entry }: { entry: SimpleEntry }) {
    const styles = useStyles();
    const { small } = useLayoutStyles();
    switch (entry.kind) {
        case 'text':
            return (
                <div className={styles.text} title={formatMoment(entry.at)}>
                    <Markdown text={entry.text} />
                </div>
            );
        case 'file':
            return (
                <div className={styles.file} title={formatMoment(entry.at)}>
                    <FileView file={entry.file} />
                </div>
            );
        case 'card':
            return <Divider at={entry.at}>A card stood here; the agent changed it further down</Divider>;
        case 'thinking':
            return (
                <Disclosure header={<span className={small}>Thinking</span>}>
                    {() => <Markdown text={entry.summary} />}
                </Disclosure>
            );
        case 'subagent':
            return (
                <Divider at={entry.at}>
                    {entry.isDeleted ? (
                        `Subagent ${entry.name} was deleted`
                    ) : (
                        <>
                            Started the subagent <TextLink to={`/agents/${entry.agentId}`}>{entry.name}</TextLink>
                        </>
                    )}
                </Divider>
            );
        case 'request':
            return <div className={small}>{requestText(entry.model, entry.usage, entry.durationMs)}</div>;
        case 'problem':
            return <Notice {...problemLook(entry)}>{entry.message}</Notice>;
        case 'blocked':
            return (
                <Notice intent="error" title="The agent is blocked.">
                    {entry.block.reason}
                </Notice>
            );
        case 'compaction':
            return <Divider at={entry.at}>The conversation grew too long and was replaced by a summary</Divider>;
        case 'setup':
            return (
                <Disclosure header={<span className={small}>The setup of the agent changed</span>}>
                    {() => (
                        <ul className={styles.changes}>
                            {entry.changes.map((change, index) => (
                                <li key={`${index}-${change}`}>{change}</li>
                            ))}
                        </ul>
                    )}
                </Disclosure>
            );
        case 'rest':
            return <Divider at={entry.at}>{restText(entry.at, entry.isStopped, entry.turn)}</Divider>;
    }
});
