import { FluentProvider } from '@fluentui/react-components';
import { MutationCache, QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { ApiError, isFinalError } from '@this/switchboard-api/error.ts';
import { createBrowserRouter } from 'react-router';
import { RouterProvider } from 'react-router/dom';
import { routes } from './routes.tsx';
import { SignInGate } from './signin/SignInGate.tsx';
import { useSystemTheme } from './theme.ts';
import { Notifications } from './ui/notify.tsx';

const ATTEMPTS = 3;

function isConflict(error: Error) {
    return error instanceof ApiError && error.kind === 'conflict_error';
}

const queryClient: QueryClient = new QueryClient({
    defaultOptions: {
        queries: { retry: (failures, error) => failures < ATTEMPTS - 1 && !isFinalError(error) },
    },
    mutationCache: new MutationCache({
        // whoever changed something sees the result when the change is reported as done
        onSuccess: (_data, _variables, _result, { meta }) =>
            meta?.changesNothing ? undefined : queryClient.invalidateQueries(),
        // a conflict says that what the page shows is out of date
        onError: (error) => (isConflict(error) ? queryClient.invalidateQueries() : undefined),
    }),
});

const router = createBrowserRouter(routes);

export function App() {
    return (
        <FluentProvider theme={useSystemTheme()}>
            <QueryClientProvider client={queryClient}>
                <Notifications>
                    <SignInGate>
                        <RouterProvider router={router} />
                    </SignInGate>
                </Notifications>
            </QueryClientProvider>
        </FluentProvider>
    );
}
