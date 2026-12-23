import { EmptyNote } from '../ui/EmptyNote.tsx';
import { Page } from '../ui/Page.tsx';
import { TextLink } from '../ui/TextLink.tsx';

/** For an address that belongs to no page. */
export function NotFoundPage() {
    return (
        <Page title="Page not found">
            <EmptyNote>
                There is nothing at this address. <TextLink to="/agents">Go to the agents</TextLink>
            </EmptyNote>
        </Page>
    );
}
