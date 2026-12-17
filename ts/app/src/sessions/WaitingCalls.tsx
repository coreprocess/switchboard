import { Button, Input, makeStyles, Textarea, tokens } from '@fluentui/react-components';
import { useMutation } from '@tanstack/react-query';
import type { IncomingEvent } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { useIsAdmin } from '../signin/SignInContext.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { CallInput } from './CallView.tsx';
import { type Call, type Conversation, MAIN, waitingCalls } from './conversation.ts';
import { sendEvents } from './sendEvents.ts';
import { callTitle } from './words.ts';

const useStyles = makeStyles({
    list: { display: 'flex', flexDirection: 'column', gap: '8px', maxHeight: '45vh', overflowY: 'auto' },
    card: {
        display: 'flex',
        flexDirection: 'column',
        gap: '10px',
        padding: '12px 14px',
        border: `1px solid ${tokens.colorPaletteYellowBorder2}`,
        borderRadius: tokens.borderRadiusXLarge,
        backgroundColor: tokens.colorNeutralBackground1,
    },
    title: { margin: 0 },
});

type CardProps = { sessionId: string; call: Call; agentName: string };

function Confirmation({ sessionId, call, agentName }: CardProps) {
    const styles = useStyles();
    const { row, grow } = useLayoutStyles();
    const [reason, setReason] = useState('');
    const decide = useMutation({
        mutationFn: (result: 'allow' | 'deny') => {
            const deny_message = result === 'deny' ? reason.trim() || null : null;
            return sendEvents(sessionId, {
                type: 'user.tool_confirmation',
                tool_use_id: call.id,
                result,
                deny_message,
            });
        },
    });
    return (
        <section className={styles.card} aria-label={`Approve ${callTitle(call)}`}>
            <p className={styles.title}>
                {agentName} wants to use <strong>{callTitle(call)}</strong>
            </p>
            <CallInput call={call} />
            <div className={row}>
                <Button appearance="primary" disabled={decide.isPending} onClick={() => decide.mutate('allow')}>
                    Allow
                </Button>
                <Button disabled={decide.isPending} onClick={() => decide.mutate('deny')}>
                    Deny
                </Button>
                <Input
                    className={grow}
                    aria-label="Reason for denying"
                    placeholder="Reason for denying (the agent reads it)"
                    value={reason}
                    onChange={(_, data) => setReason(data.value)}
                />
            </div>
            <ErrorMessage error={decide.error} />
        </section>
    );
}

function CustomTool({ sessionId, call, agentName }: CardProps) {
    const styles = useStyles();
    const { rowCentered } = useLayoutStyles();
    const isAdmin = useIsAdmin();
    const [result, setResult] = useState('');
    const respond = useMutation({
        mutationFn: (is_error: boolean) => {
            const content: Extract<IncomingEvent, { type: 'user.custom_tool_result' }>['content'] =
                result.trim() === '' ? [] : [{ type: 'text', text: result }];
            return sendEvents(sessionId, {
                type: 'user.custom_tool_result',
                custom_tool_use_id: call.id,
                content,
                is_error,
            });
        },
    });
    return (
        <section className={styles.card} aria-label={`Result of ${callTitle(call)}`}>
            <p className={styles.title}>
                {agentName} called <strong>{callTitle(call)}</strong>. The integration that offers this tool has to send
                the result.
            </p>
            <CallInput call={call} />
            {isAdmin && (
                <>
                    <Textarea
                        aria-label="Result"
                        placeholder="Or answer in its place"
                        value={result}
                        onChange={(_, data) => setResult(data.value)}
                    />
                    <div className={rowCentered}>
                        <Button disabled={respond.isPending} onClick={() => respond.mutate(false)}>
                            Send as result
                        </Button>
                        <Button disabled={respond.isPending} onClick={() => respond.mutate(true)}>
                            Send as error
                        </Button>
                    </div>
                </>
            )}
            <ErrorMessage error={respond.error} />
        </section>
    );
}

type Props = { sessionId: string; agentName: string; conversation: Conversation };

/** The calls of all threads that go on only when someone answers. */
export function WaitingCalls({ sessionId, agentName, conversation }: Props) {
    const styles = useStyles();
    const calls = waitingCalls(conversation);
    if (calls.length === 0) {
        return null;
    }
    const nameOf = (thread: string) =>
        thread === MAIN ? agentName : `The subagent ${conversation.threads.get(thread)?.agentName ?? ''}`;
    return (
        <div className={styles.list} aria-live="polite">
            {calls.map((call) => {
                const props = { sessionId, call, agentName: nameOf(call.thread) };
                return call.state === 'needs_confirmation' ? (
                    <Confirmation key={call.id} {...props} />
                ) : (
                    <CustomTool key={call.id} {...props} />
                );
            })}
        </div>
    );
}
