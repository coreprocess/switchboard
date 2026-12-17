import { Button, Spinner } from '@fluentui/react-components';
import type { ReactNode } from 'react';
import { ErrorMessage } from './ErrorMessage.tsx';

type Query<T> = { data: T | undefined; error: unknown; refetch: () => unknown };

/** Shows what a query brought, or why it brought nothing. */
export function Loaded<T>({ query, children }: { query: Query<T>; children: (data: T) => ReactNode }) {
    const failure = (
        <ErrorMessage error={query.error} actions={<Button onClick={() => query.refetch()}>Try again</Button>} />
    );
    if (query.data !== undefined) {
        return (
            <>
                {failure}
                {children(query.data)}
            </>
        );
    }
    return query.error === null ? <Spinner label="Loading" /> : failure;
}
