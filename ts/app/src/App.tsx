import { FluentProvider } from '@fluentui/react-components';
import { MutationCache, QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { ApiError } from '@this/switchboard-api/error.ts';
import { createBrowserRouter } from 'react-router';
import { RouterProvider } from 'react-router/dom';
import { routes } from './routes.tsx';
import { SignInGate } from './signin/SignInGate.tsx';
import { SignInEndedError } from './signin/signIn.ts';
import { useSystemTheme } from './theme.ts';
import { Notifications } from './ui/notify.tsx';

const ATTEMPTS = 3;

function isWorthRetrying(error: Error) {
    return !(error instanceof SignInEndedError) && !(error instanceof ApiError && error.isFinal);
}

function isConflict(error: Error) {
    return error instanceof ApiError && error.kind === 'conflict_error';
}

const queryClient: QueryClient = new QueryClient({
    defaultOptions: {
        queries: { retry: (failures, error) => failures < ATTEMPTS - 1 && isWorthRetrying(error) },
    },
    mutationCache: new MutationCache({
        // whoever changed something sees the result when the change is reported as done
        onSuccess: () => queryClient.invalidateQueries(),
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
