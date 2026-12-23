import { Button } from '@fluentui/react-components';
import { useRouteError } from 'react-router';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { Page } from '../ui/Page.tsx';

/** In place of a page that failed. */
export function RouteError() {
    return (
        <Page title="Something went wrong">
            <ErrorMessage
                error={useRouteError()}
                title="This page could not be shown"
                actions={<Button onClick={() => window.location.reload()}>Load it again</Button>}
            />
        </Page>
    );
}
