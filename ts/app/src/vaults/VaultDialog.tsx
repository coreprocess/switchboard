import type { Vault } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { FormDialog } from '../ui/FormDialog.tsx';
import { TextField } from '../ui/fields.tsx';

type Props = {
    title: string;
    submitLabel: string;
    name?: string;
    submit: (name: string) => Promise<Vault>;
    onDone?: (vault: Vault) => void;
    onClose: () => void;
};

export function VaultDialog({ title, submitLabel, name = '', submit, onDone, onClose }: Props) {
    const [text, setText] = useState(name);
    return (
        <FormDialog
            title={title}
            submitLabel={submitLabel}
            submit={() => submit(text)}
            onDone={onDone}
            onClose={onClose}
        >
            <TextField label="Name" isRequired value={text} onChange={setText} />
        </FormDialog>
    );
}
