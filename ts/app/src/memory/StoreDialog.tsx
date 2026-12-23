import type { MemoryStore, MemoryStoreSpec } from '@this/switchboard-api/types.ts';
import { type ReactNode, useState } from 'react';
import { FormDialog } from '../ui/FormDialog.tsx';
import { AreaField, TextField } from '../ui/fields.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';

type Props = {
    title: string;
    submitLabel: string;
    store?: MemoryStore;
    /** Who feels the change. */
    notice?: ReactNode;
    submit: (spec: MemoryStoreSpec) => Promise<MemoryStore>;
    onDone?: (store: MemoryStore) => void;
    onClose: () => void;
};

export function StoreDialog({ title, submitLabel, store, notice, submit, onDone, onClose }: Props) {
    const [name, setName] = useState(store?.name ?? '');
    const [description, setDescription] = useState(store?.description ?? '');
    const { flush } = useLayoutStyles();
    const send = () => submit({ name: name.trim(), description: description.trim() || null });
    return (
        <FormDialog title={title} submitLabel={submitLabel} submit={send} onDone={onDone} onClose={onClose}>
            {notice !== undefined && <p className={flush}>{notice}</p>}
            <TextField
                label="Name"
                isRequired
                value={name}
                onChange={setName}
                hint={`Also the directory agents see: /mnt/memory/${name.trim() || '<name>'}`}
            />
            <AreaField
                label="Description"
                value={description}
                onChange={setDescription}
                hint="Agents read it to know what the store is for."
            />
        </FormDialog>
    );
}
