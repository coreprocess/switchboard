import type { Memory } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { FormDialog } from '../ui/FormDialog.tsx';
import { AreaField, TextField } from '../ui/fields.tsx';
import { ABSENT, writeMemory } from './writeMemory.ts';

type Props = { storeId: string; onDone: (memory: Memory) => void; onClose: () => void };

export function NewFileDialog({ storeId, onDone, onClose }: Props) {
    const [path, setPath] = useState('');
    const [content, setContent] = useState('');
    return (
        <FormDialog
            title="New file"
            submitLabel="Create"
            submit={() => writeMemory(storeId, path.trim(), content, ABSENT)}
            onDone={onDone}
            onClose={onClose}
        >
            <TextField
                label="Path"
                isRequired
                isMonospace
                placeholder="findings/2026.md"
                hint="Folders are made from the slashes."
                value={path}
                onChange={setPath}
            />
            <AreaField label="Content" isMonospace rows={10} value={content} onChange={setContent} />
        </FormDialog>
    );
}
