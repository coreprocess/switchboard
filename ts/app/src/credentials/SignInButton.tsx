import { Button } from '@fluentui/react-components';
import { PersonKeyRegular } from '@fluentui/react-icons';
import { useMutation } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { Credential } from '@this/switchboard-api/types.ts';
import { api } from '../api.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';

/** Leads to the sign-in page of the credential's server; the browser comes back to `SignInReturnPage`. */
export function SignInButton({ credential }: { credential: Credential }) {
    const start = useMutation({
        mutationFn: () => answer(api.POST('/v1/credentials/{id}/sign_in', { params: { path: { id: credential.id } } })),
        onSuccess: ({ url }) => window.location.assign(url),
    });
    const isSignedIn = credential.status === 'active';
    return (
        <>
            <Button
                size="small"
                appearance={isSignedIn ? 'secondary' : 'primary'}
                icon={<PersonKeyRegular />}
                disabled={start.isPending || start.isSuccess}
                onClick={() => start.mutate()}
            >
                {isSignedIn ? 'Sign in again' : 'Sign in'}
            </Button>
            <ErrorMessage error={start.error} />
        </>
    );
}
