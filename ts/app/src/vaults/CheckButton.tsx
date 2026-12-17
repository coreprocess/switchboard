import { Button } from '@fluentui/react-components';
import { PlugConnectedCheckmarkRegular } from '@fluentui/react-icons';
import { useMutation } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { Credential } from '@this/switchboard-api/types.ts';
import { api } from '../api.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { useNotify } from '../ui/notify.tsx';

/** Tries whether GitHub gives the app a token for each of its accounts. */
export function CheckButton({ credential }: { credential: Credential }) {
    const notify = useNotify();
    const check = useMutation({
        mutationFn: () => answer(api.POST('/v1/credentials/{id}/check', { params: { path: { id: credential.id } } })),
        onSuccess: () => notify(`${credential.display_name} works for all of its accounts`),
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
