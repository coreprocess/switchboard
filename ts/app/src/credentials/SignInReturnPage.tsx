import { Spinner } from '@fluentui/react-components';
import { useQuery } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import { Navigate, useSearchParams } from 'react-router';
import { api } from '../api.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { Page } from '../ui/Page.tsx';
import { TextLink } from '../ui/TextLink.tsx';

/** Where the browser comes back to from the sign-in to an MCP server: hands on what the server put into the address. */
export function SignInReturnPage() {
    const [params] = useSearchParams();
    const { data, error } = useQuery({
        queryKey: ['sign_in_return', params.toString()],
        queryFn: () => {
            const body = {
                state: params.get('state') ?? '',
                code: params.get('code'),
                iss: params.get('iss'),
                error: params.get('error'),
                error_description: params.get('error_description'),
            };
            return answer(api.POST('/v1/credential_sign_ins', { body }));
        },
        // a sign-in can be finished once: asking again would hide why it failed
        retry: false,
        retryOnMount: false,
        refetchOnWindowFocus: false,
        refetchOnReconnect: false,
        staleTime: 'static',
    });
    if (data !== undefined) {
        return <Navigate to={`/environments/${data.environment_id}`} replace />;
    }
    return (
        <Page title="Sign-in to an MCP server">
            {error === null ? (
                <Spinner label="Finishing the sign-in" />
            ) : (
                <>
                    <ErrorMessage error={error} title="The sign-in did not work" />
                    <TextLink to="/environments">Go to the environments</TextLink>
                </>
            )}
        </Page>
    );
}
