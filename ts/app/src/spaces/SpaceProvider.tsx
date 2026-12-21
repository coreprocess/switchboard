import { Spinner } from '@fluentui/react-components';
import type { SpaceView } from '@this/switchboard-api/types.ts';
import { type ReactNode, useEffect, useMemo, useState } from 'react';
import { Outlet } from 'react-router';
import { EmptyNote } from '../ui/EmptyNote.tsx';
import { Page } from '../ui/Page.tsx';
import { SpaceContext, useSpaces } from './SpaceContext.ts';

/** Where the browser keeps the workspace the person looked at last. */
const STORED = 'switchboard.space';

export function SpaceProvider({ spaces, children }: { spaces: SpaceView[]; children: ReactNode }) {
    const [selected, setSelected] = useState(() => localStorage.getItem(STORED));
    const value = useMemo(
        () => ({
            spaces,
            current: spaces.find(({ id }) => id === selected) ?? spaces[0],
            select: (id: string) => {
                localStorage.setItem(STORED, id);
                setSelected(id);
            },
        }),
        [spaces, selected]
    );
    return <SpaceContext value={value}>{children}</SpaceContext>;
}

/** The pages of a workspace, for who has one. */
export function InSpace() {
    const { current } = useSpaces();
    if (current !== undefined) {
        return <Outlet />;
    }
    return (
        <Page title="No workspace yet">
            <EmptyNote>
                You have no rights in a workspace yet. An administrator of Switchboard can give you some.
            </EmptyNote>
        </Page>
    );
}

/** Shows something of a workspace. That workspace becomes the one the pages show, so that lists and rights fit. */
export function OfSpace({ spaceId, children }: { spaceId: string; children: ReactNode }) {
    const { spaces, current, select } = useSpaces();
    const isKnown = spaces.some(({ id }) => id === spaceId);
    const isCurrent = current?.id === spaceId;
    useEffect(() => {
        if (isKnown && !isCurrent) {
            select(spaceId);
        }
    }, [isKnown, isCurrent, select, spaceId]);
    // someone who lost the workspace a moment ago sees what the page has, with the rights of another one
    return isCurrent || !isKnown ? children : <Spinner label="Loading" />;
}
