import { Badge, makeStyles, mergeClasses, Spinner, tokens } from '@fluentui/react-components';
import { memo } from 'react';
import { CodeBlock } from '../ui/CodeBlock.tsx';
import { Disclosure } from '../ui/Disclosure.tsx';
import { formatDuration } from '../ui/format.ts';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import type { Call, CallState } from './conversation.ts';
import { ResultView } from './ResultView.tsx';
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
});

const STATES: Partial<Record<CallState, { text: string; color: 'danger' | 'warning' }>> = {
    waiting: { text: 'Waits for approval', color: 'warning' },
    failed: { text: 'Error', color: 'danger' },
    refused: { text: 'Refused', color: 'danger' },
};

function CallHeader({ call, prefix }: { call: Call; prefix?: string }) {
    const styles = useStyles();
    const { small } = useLayoutStyles();
    const state = STATES[call.state];
    const title = callTitle(call);
    return (
        <>
            <span className={styles.name}>{prefix === undefined ? title : `${prefix} ${title}`}</span>
            <span className={styles.summary}>{callSummary(call)}</span>
            {state !== undefined && (
                <Badge appearance="tint" color={state.color}>
                    {state.text}
                </Badge>
            )}
            {call.state === 'running' && <Spinner size="extra-tiny" aria-label="Running" />}
            {call.endedAt !== undefined && call.state !== 'refused' && (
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
    if (call.endedAt === undefined || call.state === 'refused') {
        return null;
    }
    if (call.result.length === 0) {
        return <p className={mergeClasses(flush, small)}>Nothing came back.</p>;
    }
    return <ResultView id={call.id} content={call.result} />;
}

function Decision({ call }: { call: Call }) {
    const { flush, small } = useLayoutStyles();
    if (call.decision === undefined) {
        return null;
    }
    const { by, note } = call.decision;
    return (
        <p className={mergeClasses(flush, small)}>
            {call.state === 'refused' ? 'Refused' : 'Allowed'} by {by}
            {note && `: ${note}`}
        </p>
    );
}

type Props = { call: Call; startsOpen?: boolean };

/** A tool call with its input, who decided about it, and its result. */
export const CallView = memo(function CallView({ call, startsOpen }: Props) {
    const { flush, small } = useLayoutStyles();
    return (
        <Disclosure header={<CallHeader call={call} />} startsOpen={startsOpen}>
            {() => (
                <>
                    <CallInput call={call} />
                    <Decision call={call} />
                    <CallResult call={call} />
                    {call.isLate && (
                        <p className={mergeClasses(flush, small)}>
                            The result came after the agent had gone on; further down it stands where it arrived.
                        </p>
                    )}
                </>
            )}
        </Disclosure>
    );
});

/** The result of a call, at the place in the conversation where it arrived late. */
export const LateResultView = memo(function LateResultView({ call }: { call: Call }) {
    return (
        <Disclosure header={<CallHeader call={call} prefix="Later result of" />}>
            {() => <CallResult call={call} />}
        </Disclosure>
    );
});
