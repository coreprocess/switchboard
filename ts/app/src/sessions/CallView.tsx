import { Badge, makeStyles, mergeClasses, Spinner, tokens } from '@fluentui/react-components';
import { memo } from 'react';
import { CodeBlock } from '../ui/CodeBlock.tsx';
import { formatDuration } from '../ui/format.ts';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { ContentView } from './ContentView.tsx';
import type { Call, CallState, Conversation } from './conversation.ts';
import { Disclosure } from './Disclosure.tsx';
import { EntryList } from './EntryList.tsx';
import { callSummary, callTitle } from './words.ts';

const useStyles = makeStyles({
    name: { fontWeight: tokens.fontWeightSemibold, flexShrink: 0, maxWidth: '50%', overflowWrap: 'anywhere' },
    summary: {
        flex: 1,
        minWidth: 0,
        overflow: 'hidden',
        textOverflow: 'ellipsis',
        whiteSpace: 'nowrap',
        color: tokens.colorNeutralForeground2,
        fontFamily: tokens.fontFamilyMonospace,
        fontSize: tokens.fontSizeBase200,
    },
    time: { flexShrink: 0 },
    lane: { paddingLeft: '12px', borderLeft: `3px solid ${tokens.colorBrandStroke2}` },
});

const STATES: Partial<Record<CallState, { text: string; color: 'danger' | 'warning' | 'informative' }>> = {
    needs_confirmation: { text: 'Waits for your approval', color: 'warning' },
    needs_result: { text: 'Waits for a result', color: 'warning' },
    failed: { text: 'Error', color: 'danger' },
    denied: { text: 'Not allowed', color: 'danger' },
    dropped: { text: 'Interrupted', color: 'informative' },
};

function CallHeader({ call, title }: { call: Call; title: string }) {
    const styles = useStyles();
    const { small } = useLayoutStyles();
    const state = STATES[call.state];
    return (
        <>
            <span className={styles.name}>{title}</span>
            <span className={styles.summary}>{callSummary(call)}</span>
            {state !== undefined && (
                <Badge appearance="tint" color={state.color}>
                    {state.text}
                </Badge>
            )}
            {call.state === 'running' && <Spinner size="extra-tiny" aria-label="Running" />}
            {call.endedAt !== undefined && (call.state === 'done' || call.state === 'failed') && (
                <span className={mergeClasses(small, styles.time)}>
                    {formatDuration(Date.parse(call.endedAt) - Date.parse(call.startedAt))}
                </span>
            )}
        </>
    );
}

export function CallInput({ call }: { call: Pick<Call, 'input'> }) {
    return <CodeBlock text={JSON.stringify(call.input, null, 2)} label="Input" />;
}

function CallResult({ call }: { call: Call }) {
    const { flush, small } = useLayoutStyles();
    if (call.state === 'denied') {
        return <p className={flush}>Not allowed{call.denyMessage ? `: ${call.denyMessage}` : ' by a person.'}</p>;
    }
    if (call.endedAt === undefined) {
        return null;
    }
    if (call.result.length === 0) {
        return <p className={mergeClasses(flush, small)}>Nothing came back.</p>;
    }
    return <ContentView id={call.id} content={call.result} textAs="code" />;
}

type Props = { call: Call; conversation: Conversation };

/** A tool call with its input and result; the call that started a subagent holds the subagent's conversation. */
export const CallView = memo(
    function CallView({ call, conversation }: Props) {
        const styles = useStyles();
        const subagent = call.subagent === undefined ? undefined : conversation.threads.get(call.subagent);
        if (subagent === undefined) {
            return (
                <Disclosure header={<CallHeader call={call} title={callTitle(call)} />}>
                    {() => (
                        <>
                            <CallInput call={call} />
                            <CallResult call={call} />
                        </>
                    )}
                </Disclosure>
            );
        }
        const title = call.name === 'message_subagent' ? 'Message to subagent' : 'Subagent';
        return (
            <Disclosure header={<CallHeader call={call} title={`${title} ${subagent.agentName}`} />}>
                {() => (
                    <>
                        <div className={styles.lane}>
                            <EntryList thread={subagent} conversation={conversation} />
                        </div>
                        {call.state === 'failed' && <CallResult call={call} />}
                    </>
                )}
            </Disclosure>
        );
    },
    (before, after) =>
        before.call === after.call &&
        // only a subagent's conversation goes on inside a call
        (after.call.subagent === undefined || before.conversation === after.conversation)
);
