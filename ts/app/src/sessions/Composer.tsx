import { Button, makeStyles, mergeClasses, tokens } from '@fluentui/react-components';
import { SendRegular, StopRegular } from '@fluentui/react-icons';
import { useMutation } from '@tanstack/react-query';
import { type KeyboardEvent, useState } from 'react';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { AttachButton, AttachedFiles, useAttachments } from './AttachmentPicker.tsx';
import { messageContent } from './attachments.ts';
import { type Conversation, textOf } from './conversation.ts';
import { sendEvents } from './sendEvents.ts';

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
    hint: { flex: 1, minWidth: 0 },
    queued: {
        margin: 0,
        padding: '6px 12px',
        borderRadius: tokens.borderRadiusMedium,
        backgroundColor: tokens.colorNeutralBackground3,
        overflow: 'hidden',
        textOverflow: 'ellipsis',
        whiteSpace: 'nowrap',
    },
});

function hintText({ status, stopReason }: Conversation): string {
    if (status === 'running') {
        return 'The agent is working. It reads your message when it has finished its turn.';
    }
    if (stopReason?.type === 'requires_action') {
        return 'The agent waits for the answer above. It reads your message after that.';
    }
    return 'Enter sends, Shift+Enter begins a new line.';
}

/** Where people write to the agent, and stop it. */
export function Composer({ sessionId, conversation }: { sessionId: string; conversation: Conversation }) {
    const styles = useStyles();
    const { small } = useLayoutStyles();
    const [text, setText] = useState('');
    const attachments = useAttachments();
    const send = useMutation({
        mutationFn: async () =>
            sendEvents(sessionId, { type: 'user.message', content: await messageContent(text, attachments.files) }),
        onSuccess: () => {
            setText('');
            attachments.clear();
        },
    });
    const stop = useMutation({ mutationFn: () => sendEvents(sessionId, { type: 'user.interrupt' }) });

    const isEmpty = text.trim() === '' && attachments.files.length === 0;
    const isBusy = conversation.status === 'running' || conversation.stopReason?.type === 'requires_action';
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
            {conversation.queued.map((message) => (
                <p key={message.id} className={styles.queued}>
                    <span className={small}>Not read yet:</span> {textOf(message.content) || 'Attachments'}
                </p>
            ))}
            <AttachedFiles attachments={attachments} />
            <ErrorMessage error={send.error ?? stop.error} />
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
                            attachments.add(event.clipboardData.files);
                        }
                    }}
                />
                <div className={styles.buttons}>
                    <AttachButton attachments={attachments} disabled={send.isPending} />
                    <span className={mergeClasses(small, styles.hint)}>{hintText(conversation)}</span>
                    {isBusy && (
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
    );
}
