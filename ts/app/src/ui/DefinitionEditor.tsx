import { Button, MessageBar, MessageBarActions, MessageBarBody } from '@fluentui/react-components';
import { useMutation } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { EditingContext } from './Editing.ts';
import { ErrorMessage } from './ErrorMessage.tsx';
import { LeaveGuard } from './LeaveGuard.tsx';
import { isSame, mergeChanges } from './mergeChanges.ts';
import { NewerNotice } from './NewerNotice.tsx';
import { SaveBar } from './SaveBar.tsx';
import { useLayoutStyles } from './useLayoutStyles.ts';

type Props<Form, Saved> = {
    /** What the server has now, or what something new begins with. */
    current: Form;
    /**
     * When `current` was saved; absent for something new. It stays the text the server sent: a `Date` would drop the
     * microseconds, and the server would take every change for an outdated one.
     */
    updatedAt?: string;
    /** What the fields are called, to say what two people changed. */
    names: Record<keyof Form, string>;
    canEdit: boolean;
    /** Saves the form on top of the state it is based on. */
    save: (form: Form, basedOn?: string) => Promise<Saved>;
    onSaved: (saved: Saved) => void;
    children: (form: Form, change: (change: Partial<Form>) => void) => ReactNode;
};

/** A form for something that is saved as a whole. When someone else saves meanwhile, both changes come together. */
export function DefinitionEditor<Form extends object, Saved extends { updated_at: string }>(props: Props<Form, Saved>) {
    const { current, updatedAt, names, canEdit, save, onSaved, children } = props;
    const { column } = useLayoutStyles();
    const isNew = updatedAt === undefined;
    const [base, setBase] = useState({ updatedAt, form: current });
    const [form, setForm] = useState(current);
    const [clashes, setClashes] = useState<(keyof Form)[]>([]);
    const isDirty = !isSame(form, base.form);
    const saving = useMutation({
        mutationFn: (sent: { form: Form; basedOn?: string }) => save(sent.form, sent.basedOn),
        onSuccess: (saved, sent) => {
            // the form stays as it is: typing goes on while saving
            setBase({ updatedAt: saved.updated_at, form: sent.form });
            setClashes([]);
            onSaved(saved);
        },
    });
    const adopt = (kept: Form) => {
        setBase({ updatedAt, form: current });
        setForm(kept);
    };
    const isNewer = !isNew && updatedAt !== base.updatedAt && !saving.isPending;
    if (isNewer && !isDirty) {
        adopt(current);
    }
    const combine = () => {
        const both = mergeChanges(base.form, form, current);
        adopt(both.merged);
        setClashes(both.clashes);
        saving.reset();
    };
    const discard = () => {
        setForm(base.form);
        setClashes([]);
        saving.reset();
    };
    return (
        <EditingContext value={canEdit}>
            <div className={column}>{children(form, (change) => setForm((before) => ({ ...before, ...change })))}</div>
            {canEdit && (
                <SaveBar
                    isDirty={isDirty}
                    isPending={saving.isPending}
                    saveLabel={isNew ? 'Create' : 'Save'}
                    onSave={() => saving.mutate({ form, basedOn: base.updatedAt })}
                    onDiscard={isNew ? undefined : discard}
                >
                    {isNewer ? (
                        <NewerNotice what="changes" onTakeOver={combine} />
                    ) : (
                        <ErrorMessage error={saving.error} title="Not saved" />
                    )}
                    {clashes.length > 0 && (
                        <MessageBar intent="warning" layout="multiline">
                            <MessageBarBody>
                                You both changed: {clashes.map((field) => names[field]).join(', ')}. Yours was kept;
                                nothing is saved yet. “Discard changes” shows what they saved.
                            </MessageBarBody>
                            <MessageBarActions>
                                <Button onClick={() => setClashes([])}>Understood</Button>
                            </MessageBarActions>
                        </MessageBar>
                    )}
                </SaveBar>
            )}
            <LeaveGuard isDirty={isDirty && canEdit && !saving.isPending} />
        </EditingContext>
    );
}
