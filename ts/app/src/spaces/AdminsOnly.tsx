import type { ReactNode } from 'react';
import { useIsAdmin } from '../signin/SignInContext.ts';
import { EmptyNote } from '../ui/EmptyNote.tsx';
import { Page } from '../ui/Page.tsx';

/** A page for administrators; the server refuses everyone else. */
export function AdminsOnly({ title, children }: { title: string; children: ReactNode }) {
    if (useIsAdmin()) {
        return children;
    }
    return (
        <Page title={title}>
            <EmptyNote>Only administrators of Switchboard can use this page.</EmptyNote>
        </Page>
    );
}
