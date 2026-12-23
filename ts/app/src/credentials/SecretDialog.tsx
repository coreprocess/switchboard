import { MessageBar, MessageBarBody, MessageBarTitle } from '@fluentui/react-components';
import { useState } from 'react';
import { FormDialog } from '../ui/FormDialog.tsx';
import { TextField } from '../ui/fields.tsx';
import type { SavedCredential } from './CredentialDialog.tsx';
import { storeSecret } from './storeSecret.ts';

type Props = SavedCredential & { onDone: () => void; onClose: () => void };

export function SecretDialog({ credential, missing, onDone, onClose }: Props) {
    const { auth, display_name: name } = credential;
    const [secret, setSecret] = useState(missing?.secret ?? '');
    const target = auth.type === 'environment_variable' ? auth.allowed_hosts.join(', ') : 'the MCP server';
    return (
        <FormDialog
            title={`Set the secret of “${name}”`}
            submitLabel="Store"
            submit={() => storeSecret(credential, secret)}
            onDone={onDone}
            onClose={onClose}
        >
            {missing !== undefined && (
                <MessageBar intent="warning" layout="multiline">
                    <MessageBarBody>
                        <MessageBarTitle>“{name}” is saved, but has no secret yet</MessageBarTitle> {missing.reason}
                    </MessageBarBody>
                </MessageBar>
            )}
            <TextField
                label={auth.type === 'static_bearer' ? 'Token' : 'Value'}
                type="password"
                isRequired
                hint={`Only ${target} gets it. It replaces the one stored now, is stored encrypted and never shown again.`}
                value={secret}
                onChange={setSecret}
            />
        </FormDialog>
    );
}
