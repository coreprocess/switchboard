import { Button } from '@fluentui/react-components';
import { isRouteErrorResponse, useRouteError } from 'react-router';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { Page } from '../ui/Page.tsx';

/** In place of a page that does not exist or failed. */
export function RouteError() {
    const error = useRouteError();
    if (isRouteErrorResponse(error) && error.status === 404) {
        return (
            <Page title="Page not found">
                <p>There is nothing at this address.</p>
            </Page>
        );
    }
    return (
        <Page title="Something went wrong">
            <ErrorMessage
                error={error}
                title="This page could not be shown"
                actions={<Button onClick={() => window.location.reload()}>Load it again</Button>}
            />
        </Page>
    );
}
