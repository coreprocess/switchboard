import { Button, Input, makeStyles, mergeClasses, tokens } from '@fluentui/react-components';
import { useMutation } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import { useEffect, useRef, useState } from 'react';
import { api } from '../api.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { useAgentId } from './AgentContext.ts';
import { CallInput } from './CallView.tsx';
import type { Call } from './conversation.ts';
import { callTitle } from './words.ts';

const useStyles = makeStyles({
    list: { display: 'flex', flexDirection: 'column', gap: '8px', maxHeight: '40vh', overflowY: 'auto' },
    card: {
        display: 'flex',
        flexDirection: 'column',
        gap: '10px',
        padding: '12px 14px',
        border: `1px solid ${tokens.colorPaletteYellowBorder2}`,
        borderRadius: tokens.borderRadiusXLarge,
        backgroundColor: tokens.colorNeutralBackground1,
    },
    wanted: { outline: `2px solid ${tokens.colorBrandStroke1}`, outlineOffset: '-2px' },
});

type ApprovalProps = { call: Call; canDecide: boolean; isWanted: boolean };

function Approval({ call, canDecide, isWanted }: ApprovalProps) {
    const styles = useStyles();
    const { row, grow, flush, small } = useLayoutStyles();
    const agentId = useAgentId();
    const [note, setNote] = useState('');
    const element = useRef<HTMLElement>(null);
    const decide = useMutation({
        mutationFn: (allowed: boolean) => {
            const params = { path: { id: agentId, call_id: call.id } };
            const body = { allowed, note: note.trim() || undefined };
            return answer(api.POST('/v1/agents/{id}/calls/{call_id}/decision', { params, body }));
        },
    });
    // whoever followed a link to this call begins right here
    useEffect(() => {
        if (isWanted) {
            element.current?.scrollIntoView({ block: 'nearest' });
            element.current?.focus({ preventScroll: true });
        }
    }, [isWanted]);
    const isDecided = decide.isPending || decide.isSuccess;
    return (
        <section
            ref={element}
            tabIndex={-1}
            className={mergeClasses(styles.card, isWanted && styles.wanted)}
            aria-label={`Approve ${callTitle(call)}`}
        >
            <p className={flush}>
                The agent wants to use <strong>{callTitle(call)}</strong>
            </p>
            <CallInput call={call} />
            {canDecide ? (
                <div className={row}>
                    <Button appearance="primary" disabled={isDecided} onClick={() => decide.mutate(true)}>
                        Allow
                    </Button>
                    <Button disabled={isDecided} onClick={() => decide.mutate(false)}>
                        Refuse
                    </Button>
                    <Input
                        className={grow}
                        aria-label="Note for the agent"
                        placeholder="Note for the agent (optional)"
                        value={note}
                        onChange={(_, data) => setNote(data.value)}
                    />
                </div>
            ) : (
                <p className={mergeClasses(flush, small)}>
                    Whoever started the agent decides, or someone who may write to all agents of the workspace.
                </p>
            )}
            <ErrorMessage error={decide.error} />
        </section>
    );
}

type Props = {
    calls: Call[];
    canDecide: boolean;
    /** The call a link leads to. */
    wantedCall?: string;
};

/** The calls that are carried out only when a person allows it. */
export function Approvals({ calls, canDecide, wantedCall }: Props) {
    const styles = useStyles();
    if (calls.length === 0) {
        return null;
    }
    return (
        <div className={styles.list} aria-live="polite">
            {calls.map((call) => (
                <Approval key={call.id} call={call} canDecide={canDecide} isWanted={call.id === wantedCall} />
            ))}
        </div>
    );
}
