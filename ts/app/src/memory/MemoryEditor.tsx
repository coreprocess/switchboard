import { Button, MessageBar, MessageBarActions, MessageBarBody, MessageBarTitle } from '@fluentui/react-components';
import { DeleteRegular } from '@fluentui/react-icons';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import type { Memory } from '@this/switchboard-api/types.ts';
import { useEffect, useState } from 'react';
import { memoryQuery } from '../queries.ts';
import { ConfirmButton } from '../ui/ConfirmButton.tsx';
import { CopyButton } from '../ui/CopyButton.tsx';
import { DiffView } from '../ui/DiffView.tsx';
import { EditingContext } from '../ui/Editing.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { AreaField } from '../ui/fields.tsx';
import { formatBytes } from '../ui/format.ts';
import { LeaveGuard } from '../ui/LeaveGuard.tsx';
import { Moment } from '../ui/Moment.tsx';
import { useNotify } from '../ui/notify.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { ABSENT, deleteMemory, writeMemory } from './writeMemory.ts';

type Props = {
    storeId: string;
    /** The file as the server has it now, or had it last. */
    memory: Memory;
    isDeleted: boolean;
    canEdit: boolean;
    /** Tells whether there is text that is not saved. */
    onDraft: (hasDraft: boolean) => void;
};

/** Shows and changes one file. What a session writes meanwhile is never overwritten unseen. */
export function MemoryEditor({ storeId, memory, isDeleted, canEdit, onDraft }: Props) {
    const { column, rowCentered, small } = useLayoutStyles();
    const notify = useNotify();
    const queries = useQueryClient();
    const current = isDeleted ? { ...memory, content: '', content_sha256: ABSENT } : memory;
    const [base, setBase] = useState(current);
    const [text, setText] = useState(current.content ?? '');
    const isDirty = text !== (base.content ?? '');
    useEffect(() => onDraft(isDirty), [onDraft, isDirty]);

    const adopt = (saved: Memory, content = saved.content ?? '') => {
        setBase(saved);
        setText(content);
    };
    const saving = useMutation({
        mutationFn: (sent: { text: string; basedOn: string }) =>
            writeMemory(storeId, memory.path, sent.text, sent.basedOn),
        onSuccess: (saved, sent) => {
            // until the file is read again, its old content would look like someone else's change
            queries.setQueryData(memoryQuery(storeId, memory.path).queryKey, saved);
            // the text stays as it is: typing goes on while saving. Other content is someone else's, who was as fast.
            if (saved.content === sent.text) {
                setBase(saved);
            }
            notify(`Saved ${memory.path}`);
        },
    });
    const isNewer = current.content_sha256 !== base.content_sha256 && !saving.isPending;
    if (isNewer && !isDirty) {
        adopt(current);
    }

    return (
        <EditingContext value={canEdit}>
            <div className={rowCentered}>
                <span className={small}>
                    {formatBytes(memory.size_bytes)}, changed <Moment time={memory.updated_at} />
                </span>
                <CopyButton text={text} label="Copy the content" />
                {canEdit && !isDeleted && (
                    <ConfirmButton
                        label="Delete"
                        size="small"
                        icon={<DeleteRegular />}
                        question={`Delete “${memory.path}”?`}
                        consequence="Agents no longer find the file. Its history stays, so it can be restored."
                        action={() => deleteMemory(storeId, memory.path, memory.content_sha256)}
                    />
                )}
            </div>
            <AreaField label="Content" isMonospace rows={22} value={text} onChange={setText} />
            {isNewer && isDirty ? (
                <div className={column}>
                    <MessageBar intent="warning" layout="multiline">
                        <MessageBarBody>
                            <MessageBarTitle>
                                The file was {isDeleted ? 'deleted' : 'changed'} meanwhile.
                            </MessageBarTitle>{' '}
                            Your text is still here and not saved. Below is how it differs from the newer content.
                        </MessageBarBody>
                        <MessageBarActions>
                            <Button onClick={() => adopt(current, text)}>Keep my text</Button>
                            <Button onClick={() => adopt(current)}>
                                {isDeleted ? 'Drop my text' : 'Load the newer content'}
                            </Button>
                        </MessageBarActions>
                    </MessageBar>
                    <DiffView before={current.content ?? ''} after={text} />
                </div>
            ) : (
                <ErrorMessage error={saving.error} title="Not saved" />
            )}
            {canEdit && (
                <div className={rowCentered}>
                    <Button
                        appearance="primary"
                        disabled={!isDirty || isNewer || saving.isPending}
                        onClick={() => saving.mutate({ text, basedOn: base.content_sha256 })}
                    >
                        Save
                    </Button>
                    <Button disabled={!isDirty || saving.isPending} onClick={() => setText(base.content ?? '')}>
                        Discard changes
                    </Button>
                </div>
            )}
            <LeaveGuard isDirty={isDirty && canEdit && !saving.isPending} />
        </EditingContext>
    );
}
