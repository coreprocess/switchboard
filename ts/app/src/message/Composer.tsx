import { Button, makeStyles, mergeClasses, tokens } from '@fluentui/react-components';
import { SendRegular, StopRegular } from '@fluentui/react-icons';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { AgentStatus } from '@this/switchboard-api/types.ts';
import { type KeyboardEvent, useState } from 'react';
import { api } from '../api.ts';
import { crewQuery } from '../queries.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { LeaveGuard } from '../ui/LeaveGuard.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { AttachButton, AttachedFiles, useAttachments } from './AttachmentPicker.tsx';
import { toMessage } from './attachments.ts';

const useStyles = makeStyles({
    root: { display: 'flex', flexDirection: 'column', gap: '8px' },
    frame: {
        display: 'flex',
        flexDirection: 'column',
        gap: '4px',
        padding: '8px',
        border: `1px solid ${tokens.colorNeutralStroke1}`,
        borderRadius: tokens.borderRadiusXLarge,
        backgroundColor: tokens.colorNeutralBackground1,
        ':focus-within': { outline: `2px solid ${tokens.colorCompoundBrandStroke}`, outlineOffset: '-1px' },
    },
    text: {
        minHeight: '44px',
        maxHeight: '320px',
        padding: '4px 8px',
        border: 'none',
        outlineStyle: 'none',
        resize: 'none',
        fieldSizing: 'content',
        color: tokens.colorNeutralForeground1,
        backgroundColor: 'transparent',
        fontFamily: tokens.fontFamilyBase,
        fontSize: tokens.fontSizeBase300,
        lineHeight: tokens.lineHeightBase300,
        '::placeholder': { color: tokens.colorNeutralForeground3, opacity: 1 },
    },
    buttons: { display: 'flex', alignItems: 'center', gap: '8px', flexWrap: 'wrap' },
    hint: { flex: 1, minWidth: 0, '@media (max-width: 640px)': { flexBasis: '100%', order: -1, paddingLeft: '8px' } },
    right: { display: 'flex', gap: '8px', marginLeft: 'auto' },
});

function hintText(status: AgentStatus): string {
    switch (status) {
        case 'working':
            return 'The agent reads your message between two steps of its work.';
        case 'blocked':
            return 'The agent is blocked. Your message lets it try again.';
        case 'sleeping':
            return 'Your message wakes the agent.';
    }
}

type Props = {
    agentId: string;
    crewId: string;
    status: AgentStatus;
    /** Whether something goes on that can be stopped. */
    canStop: boolean;
};

/** Where people write to the agent, and stop it. Enter sends, Shift+Enter begins a new line. */
export function Composer({ agentId, crewId, status, canStop }: Props) {
    const styles = useStyles();
    const { small } = useLayoutStyles();
    const queries = useQueryClient();
    const [text, setText] = useState('');
    const attachments = useAttachments();
    const params = { path: { id: agentId } };
    const send = useMutation({
        mutationFn: async () => {
            const body = await toMessage(text, attachments.files);
            return answer(api.POST('/v1/agents/{id}/messages', { params, body }));
        },
        // the conversation shows by itself what a message leads to; nobody has to wait for more than its arrival
        meta: { changesNothing: true },
        onSuccess: () => {
            setText('');
            attachments.clear();
            queries.invalidateQueries({ queryKey: crewQuery(crewId).queryKey });
        },
    });
    const stop = useMutation({ mutationFn: () => answer(api.POST('/v1/agents/{id}/stop', { params })) });

    const isEmpty = text.trim() === '' && attachments.files.length === 0;
    const submit = () => {
        if (!isEmpty && !send.isPending) {
            send.mutate();
        }
    };
    const onKeyDown = (event: KeyboardEvent) => {
        if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
            event.preventDefault();
            submit();
        }
    };

    return (
        <div className={styles.root}>
            <AttachedFiles attachments={attachments} disabled={send.isPending} />
            <ErrorMessage error={send.error ?? stop.error} />
            <LeaveGuard isDirty={!isEmpty} />
            <div className={styles.frame}>
                <textarea
                    className={styles.text}
                    aria-label="Message to the agent"
                    placeholder="Write to the agent"
                    readOnly={send.isPending}
                    value={text}
                    onChange={(event) => setText(event.target.value)}
                    onKeyDown={onKeyDown}
                    onPaste={(event) => {
                        if (event.clipboardData.files.length > 0) {
                            event.preventDefault();
                            if (!send.isPending) {
                                attachments.add(event.clipboardData.files);
                            }
                        }
                    }}
                />
                <div className={styles.buttons}>
                    <AttachButton attachments={attachments} disabled={send.isPending} />
                    <span className={mergeClasses(small, styles.hint)}>{hintText(status)}</span>
                    <div className={styles.right}>
                        {canStop && (
                            <Button icon={<StopRegular />} disabled={stop.isPending} onClick={() => stop.mutate()}>
                                Stop
                            </Button>
                        )}
                        <Button
                            appearance="primary"
                            icon={<SendRegular />}
                            disabled={isEmpty || send.isPending}
                            onClick={submit}
                        >
                            Send
                        </Button>
                    </div>
                </div>
            </div>
        </div>
    );
}
