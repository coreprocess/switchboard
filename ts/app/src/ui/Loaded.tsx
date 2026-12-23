import { Button, Spinner } from '@fluentui/react-components';
import { isNotFound } from '@this/switchboard-api/error.ts';
import type { ReactNode } from 'react';
import { EmptyNote } from './EmptyNote.tsx';
import { ErrorMessage } from './ErrorMessage.tsx';
import { Page, type Parent } from './Page.tsx';
import { TextLink } from './TextLink.tsx';

type Query<T> = { data: T | undefined; error: unknown; refetch: () => unknown };

type Props<T> = {
    query: Query<T>;
    /** The list that something with a page of its own belongs to; the way on when it does not exist. */
    parent?: Parent;
    children: (data: T) => ReactNode;
};

/** Shows what a query brought, or why it brought nothing. */
export function Loaded<T>({ query, parent, children }: Props<T>) {
    const { data, error } = query;
    const back = parent !== undefined && isNotFound(error) && (
        <TextLink to={parent.to}>Go to the list: {parent.label}</TextLink>
    );
    if (data === undefined && back) {
        return (
            <Page title="Not found" parent={parent}>
                <EmptyNote>This was deleted, never existed, or is not for you to see. {back}</EmptyNote>
            </Page>
        );
    }
    const failure = (
        <ErrorMessage error={error} actions={back || <Button onClick={() => query.refetch()}>Try again</Button>} />
    );
    if (data !== undefined) {
        return (
            <>
                {failure}
                {children(data)}
            </>
        );
    }
    return error === null ? <Spinner label="Loading" /> : failure;
}
