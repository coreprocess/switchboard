import { Button } from '@fluentui/react-components';
import { PlugConnectedCheckmarkRegular } from '@fluentui/react-icons';
import { useMutation } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { Credential } from '@this/switchboard-api/types.ts';
import { api } from '../api.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { useNotify } from '../ui/notify.tsx';
import { checkText } from './githubAppForm.ts';

/** Tries out a credential that works without a secret. */
export function CheckButton({ credential }: { credential: Credential }) {
    const notify = useNotify();
    const check = useMutation({
        mutationFn: () => answer(api.POST('/v1/credentials/{id}/check', { params: { path: { id: credential.id } } })),
        onSuccess: (check) => notify(checkText(credential.display_name, check)),
    });
    return (
        <>
            <Button
                size="small"
                icon={<PlugConnectedCheckmarkRegular />}
                disabled={check.isPending}
                onClick={() => check.mutate()}
            >
                {check.isPending ? 'Checking…' : 'Check'}
            </Button>
            <ErrorMessage error={check.error} />
        </>
    );
}
