import {
    MessageBar,
    MessageBarBody,
    MessageBarTitle,
    makeStyles,
    mergeClasses,
    tokens,
} from '@fluentui/react-components';
import type { SessionError, StopReason, Usage } from '@this/switchboard-api/types.ts';
import { memo, type ReactNode } from 'react';
import { formatCompact, formatDuration, formatMoment, formatUsd, inputTokens } from '../ui/format.ts';
import { Markdown } from '../ui/Markdown.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { ContentView, DocumentView } from './ContentView.tsx';
import type { Entry, Turn } from './conversation.ts';
import { Disclosure } from './Disclosure.tsx';
import { stopText } from './words.ts';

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
        backgroundColor: tokens.colorBrandBackground2,
        color: tokens.colorNeutralForeground1,
    },
    message: { display: 'flex', flexDirection: 'column', gap: '8px', padding: '2px 0' },
    divider: {
        display: 'flex',
        alignItems: 'center',
        gap: '12px',
        padding: '6px 0',
        textAlign: 'center',
        '::before': { content: '""', flex: 1, borderTop: `1px solid ${tokens.colorNeutralStroke2}` },
        '::after': { content: '""', flex: 1, borderTop: `1px solid ${tokens.colorNeutralStroke2}` },
    },
    failed: { color: tokens.colorPaletteRedForeground1 },
});

function Divider({ at, isFailure, children }: { at: string; isFailure?: boolean; children: ReactNode }) {
    const styles = useStyles();
    const { small } = useLayoutStyles();
    return (
        <div className={mergeClasses(small, styles.divider, isFailure && styles.failed)} title={formatMoment(at)}>
            <span>{children}</span>
        </div>
    );
}

const FAILURES: StopReason['type'][] = ['retries_exhausted', 'budget_reached', 'refusal'];

function StopView({ at, reason, turn }: { at: string; reason: StopReason; turn: Turn }) {
    const took = Date.parse(at) - Date.parse(turn.startedAt);
    const parts = [
        turn.isInterrupted ? 'Someone stopped the agent' : stopText(reason),
        formatDuration(took),
        turn.requests === 1 ? '1 model request' : `${turn.requests} model requests`,
        turn.costUsd > 0 ? formatUsd(turn.costUsd) : undefined,
    ];
    return (
        <Divider at={at} isFailure={FAILURES.includes(reason.type)}>
            {parts.filter((part) => part !== undefined).join(' · ')}
        </Divider>
    );
}

function ErrorView({ error }: { error: SessionError }) {
    return (
        <MessageBar intent={error.retrying ? 'warning' : 'error'} layout="multiline">
            <MessageBarBody>
                <MessageBarTitle>{error.retrying ? 'A problem; trying again' : 'Error'}</MessageBarTitle>{' '}
                {error.message}
            </MessageBarBody>
        </MessageBar>
    );
}

function RequestView({ model, usage, durationMs }: { model: string; usage: Usage; durationMs: number }) {
    const { small } = useLayoutStyles();
    const cached = usage.cache_read_input_tokens;
    const parts = [
        model,
        formatDuration(durationMs),
        `${formatCompact(inputTokens(usage))} tokens in${cached > 0 ? ` (${formatCompact(cached)} cached)` : ''}`,
        `${formatCompact(usage.output_tokens)} out`,
        usage.list_cost_usd > 0 ? formatUsd(usage.list_cost_usd) : undefined,
    ];
    return <div className={small}>{parts.filter((part) => part !== undefined).join(' · ')}</div>;
}

/** One entry of a thread, except tool calls. */
export const EntryView = memo(function EntryView({ entry }: { entry: Entry }) {
    const styles = useStyles();
    const { small } = useLayoutStyles();
    switch (entry.kind) {
        case 'user':
            return (
                <div className={styles.bubble} title={formatMoment(entry.at)}>
                    {entry.sentBy !== undefined && <span className={small}>{entry.sentBy}</span>}
                    <ContentView id={entry.id} content={entry.content} textAs="plain" />
                </div>
            );
        case 'prompt':
            return (
                <div className={styles.bubble} title={formatMoment(entry.at)}>
                    <span className={small}>The agent asks</span>
                    <Markdown text={entry.text} />
                </div>
            );
        case 'message':
            return (
                <div className={styles.message} title={formatMoment(entry.at)}>
                    <ContentView id={entry.id} content={entry.content} textAs="markdown" />
                </div>
            );
        case 'file':
            return <DocumentView source={{ type: 'file', file_id: entry.fileId }} title={entry.name} />;
        case 'thinking':
            return (
                <Disclosure header={<span className={small}>Thinking</span>}>
                    {() => <Markdown text={entry.summary} />}
                </Disclosure>
            );
        case 'request':
            return <RequestView {...entry} />;
        case 'error':
            return <ErrorView error={entry.error} />;
        case 'compaction':
            return <Divider at={entry.at}>The conversation grew too long and was replaced by a summary</Divider>;
        case 'stop':
            return <StopView at={entry.at} reason={entry.reason} turn={entry.turn} />;
        case 'ended':
            return <Divider at={entry.at}>The session was ended</Divider>;
        case 'call':
            return null;
    }
});
