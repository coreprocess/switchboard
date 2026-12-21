import type { ReactNode } from 'react';
import { useIsAdmin } from '../signin/SignInContext.ts';
import { EmptyNote } from '../ui/EmptyNote.tsx';
import { Page } from '../ui/Page.tsx';

/** Workspaces and their members are managed by administrators; the server refuses everyone else. */
export function AdminsOnly({ children }: { children: ReactNode }) {
    if (useIsAdmin()) {
        return children;
    }
    return (
        <Page title="Workspaces">
            <EmptyNote>Only administrators of Switchboard manage workspaces.</EmptyNote>
        </Page>
    );
}
