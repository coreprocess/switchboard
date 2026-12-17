import { useMutation } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { EditingContext } from './Editing.ts';
import { ErrorMessage } from './ErrorMessage.tsx';
import { LeaveGuard } from './LeaveGuard.tsx';
import { SaveBar } from './SaveBar.tsx';
import { useLayoutStyles } from './useLayoutStyles.ts';

type Props<Form, Saved> = {
    start: Form;
    isNew: boolean;
    canEdit: boolean;
    save: (form: Form) => Promise<Saved>;
    onSaved: (saved: Saved) => void;
    children: (form: Form, change: (change: Partial<Form>) => void) => ReactNode;
};

/** A form for something that is saved as a whole. */
export function DefinitionEditor<Form extends object, Saved>(props: Props<Form, Saved>) {
    const { start, isNew, canEdit, save, onSaved, children } = props;
    const { column } = useLayoutStyles();
    const [base, setBase] = useState(start);
    const [form, setForm] = useState(start);
    const isDirty = JSON.stringify(form) !== JSON.stringify(base);
    const saving = useMutation({
        mutationFn: save,
        onSuccess: (saved, sent) => {
            setBase(sent);
            onSaved(saved);
        },
    });
    const discard = () => {
        setForm(base);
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
                    onSave={() => saving.mutate(form)}
                    onDiscard={isNew ? undefined : discard}
                >
                    <ErrorMessage error={saving.error} title="Not saved" />
                </SaveBar>
            )}
            <LeaveGuard isDirty={isDirty && canEdit && !saving.isPending} />
        </EditingContext>
    );
}
