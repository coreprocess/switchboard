import { Button, MessageBar, MessageBarActions, MessageBarBody } from '@fluentui/react-components';
import { useMutation } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { ConfirmDialog } from './ConfirmDialog.tsx';
import { EditingContext } from './Editing.ts';
import { ErrorMessage } from './ErrorMessage.tsx';
import { LeaveGuard } from './LeaveGuard.tsx';
import { isSame, mergeChanges } from './mergeChanges.ts';
import { NewerNotice } from './NewerNotice.tsx';
import { SaveBar } from './SaveBar.tsx';
import { useLayoutStyles } from './useLayoutStyles.ts';

type Props<Form, Saved, Revision> = {
    /** What the server has now, or what something new begins with. */
    current: Form;
    /**
     * Tells saved states apart: a version, or the time of the last change exactly as the server sent it (a `Date` would
     * drop the microseconds, and the server would take every change for an outdated one). Absent for something new.
     */
    revision?: Revision;
    /** Stands behind `save` where it is used: TypeScript learns there what is saved. */
    revisionOf: (saved: Saved) => Revision;
    /** What the fields are called, to say what two people changed. */
    names: Record<keyof Form, string>;
    canEdit: boolean;
    /** What has to be corrected before anything can be saved. */
    problem?: (form: Form) => string | undefined;
    /** Who feels the change; asked before saving, and shown to the person when there is someone. */
    warn?: () => Promise<string | undefined>;
    /** Saves the form on top of the state it is based on. */
    save: (form: Form, basedOn?: Revision) => Promise<Saved>;
    onSaved: (saved: Saved) => void;
    children: (form: Form, change: (change: Partial<Form>) => void) => ReactNode;
};

/** A form for something that is saved as a whole. When someone else saves meanwhile, both changes come together. */
export function DefinitionEditor<Form extends object, Saved, Revision extends string | number>(
    props: Props<Form, Saved, Revision>
) {
    const { current, revision, revisionOf, names, canEdit, problem, warn, save, onSaved, children } = props;
    const { column } = useLayoutStyles();
    const isNew = revision === undefined;
    const [base, setBase] = useState({ revision, form: current });
    const [form, setForm] = useState(current);
    const [clashes, setClashes] = useState<(keyof Form)[]>([]);
    const isDirty = !isSame(form, base.form);
    const saving = useMutation({
        mutationFn: (sent: { form: Form; basedOn?: Revision }) => save(sent.form, sent.basedOn),
        onSuccess: (saved, sent) => {
            // the form stays as it is: typing goes on while saving
            setBase({ revision: revisionOf(saved), form: sent.form });
            setClashes([]);
            onSaved(saved);
        },
    });
    const send = () => saving.mutate({ form, basedOn: base.revision });
    const warning = useMutation({
        mutationFn: async () => warn?.(),
        meta: { changesNothing: true },
        onSuccess: (text) => {
            if (text === undefined) {
                send();
            }
        },
    });
    const adopt = (kept: Form) => {
        setBase({ revision, form: current });
        setForm(kept);
    };
    const isNewer = !isNew && revision !== base.revision && !saving.isPending;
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
    const saveLabel = isNew ? 'Create' : 'Save';
    // the page of something new is left as soon as it exists, and what was typed meanwhile would be lost with it
    const isCreating = isNew && (saving.isPending || saving.isSuccess);
    return (
        <EditingContext value={canEdit && !isCreating}>
            <div className={column}>{children(form, (change) => setForm((before) => ({ ...before, ...change })))}</div>
            {canEdit && (
                <SaveBar
                    isDirty={isDirty}
                    isPending={saving.isPending || warning.isPending}
                    problem={isDirty ? problem?.(form) : undefined}
                    saveLabel={saveLabel}
                    onSave={() => warning.mutate()}
                    onDiscard={isNew ? undefined : discard}
                >
                    {isNewer ? (
                        <NewerNotice what="changes" onTakeOver={combine} />
                    ) : (
                        <ErrorMessage error={warning.error ?? saving.error} title="Not saved" />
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
            {warning.data !== undefined && (
                <ConfirmDialog
                    question="Save this change?"
                    consequence={warning.data}
                    label={saveLabel}
                    onConfirm={() => {
                        warning.reset();
                        send();
                    }}
                    onClose={() => warning.reset()}
                />
            )}
            <LeaveGuard isDirty={isDirty && canEdit} />
        </EditingContext>
    );
}
