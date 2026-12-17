import type { Credential } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { FormDialog } from '../ui/FormDialog.tsx';
import { TextField } from '../ui/fields.tsx';
import { storeSecret } from './storeSecret.ts';

type Props = { credential: Credential; onDone: () => void; onClose: () => void };

export function SecretDialog({ credential, onDone, onClose }: Props) {
    const [secret, setSecret] = useState('');
    return (
        <FormDialog
            title={`Set the secret of “${credential.display_name}”`}
            submitLabel="Store"
            submit={() => storeSecret(credential.id, secret)}
            onDone={onDone}
            onClose={onClose}
        >
            <TextField
                label={credential.auth.type === 'static_bearer' ? 'Token' : 'Value'}
                type="password"
                isRequired
                hint="It replaces the one stored now. It is stored encrypted and never shown again."
                value={secret}
                onChange={setSecret}
            />
        </FormDialog>
    );
}
