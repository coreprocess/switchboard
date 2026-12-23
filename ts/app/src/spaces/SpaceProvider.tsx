import type { SpaceView } from '@this/switchboard-api/types.ts';
import { type ReactNode, useEffect, useMemo, useState } from 'react';
import { Outlet, useLocation } from 'react-router';
import { EmptyNote } from '../ui/EmptyNote.tsx';
import { Page } from '../ui/Page.tsx';
import { chosenSpace } from './chosenSpace.ts';
import { SpaceContext, useSpaces } from './SpaceContext.ts';

/** Where the browser keeps the workspace the person looked at last. */
const STORED = 'switchboard.space';

export function SpaceProvider({ spaces, children }: { spaces: SpaceView[]; children: ReactNode }) {
    const [selected, select] = useState(() => localStorage.getItem(STORED));
    const { key, state } = useLocation();
    const [seenKey, setSeenKey] = useState(key);
    if (key !== seenKey) {
        setSeenKey(key);
        select(chosenSpace(state) ?? selected);
    }
    useEffect(() => {
        if (selected !== null) {
            localStorage.setItem(STORED, selected);
        }
    }, [selected]);
    const value = useMemo(
        () => ({ spaces, current: spaces.find(({ id }) => id === selected) ?? spaces[0], select }),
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

/**
 * Shows something of a workspace, with the rights there. The workspace becomes the one all pages show when this one opens,
 * and only then: whoever chooses another one meanwhile leaves the page, or stays because of unsaved changes.
 */
export function OfSpace({ spaceId, children }: { spaceId: string; children: ReactNode }) {
    const { spaces, current, select } = useSpaces();
    const own = spaces.find(({ id }) => id === spaceId);
    const isKnown = own !== undefined;
    useEffect(() => {
        if (isKnown) {
            select(spaceId);
        }
    }, [isKnown, select, spaceId]);
    // someone who lost the workspace a moment ago sees what the page has, with the rights of another one
    const value = useMemo(() => ({ spaces, current: own ?? current, select }), [spaces, own, current, select]);
    return <SpaceContext value={value}>{children}</SpaceContext>;
}
