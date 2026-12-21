import type { Rights, Session, SpaceView } from '@this/switchboard-api/types.ts';
import { createContext, useContext } from 'react';
import { usePerson } from '../signin/SignInContext.ts';

export type Right = keyof Rights;

type Spaces = {
    /** The workspaces the person has a right in; all of them for admins. */
    spaces: SpaceView[];
    /** The one whose things the pages show; none for someone without a workspace. */
    current: SpaceView | undefined;
    select: (id: string) => void;
};

export const SpaceContext = createContext<Spaces | undefined>(undefined);

export function useSpaces(): Spaces {
    const spaces = useContext(SpaceContext);
    if (spaces === undefined) {
        throw new Error('The workspaces are not loaded here.');
    }
    return spaces;
}

/** The workspace whose things the page shows. Only for pages inside `InSpace`. */
export function useSpace(): SpaceView {
    const { current } = useSpaces();
    if (current === undefined) {
        throw new Error('There is no workspace here.');
    }
    return current;
}

/** Whether the person has a right in the workspace the page shows. The server decides; this only hides what it would refuse. */
export function useCan(right: Right): boolean {
    return useSpace().rights[right] === true;
}

/** People write to the sessions they started where they may run agents, and to all of them with `continue_all`. */
export function useCanContinue(session: Session): boolean {
    const { identity } = usePerson();
    const canRun = useCan('run');
    const canContinueAll = useCan('continue_all');
    return canContinueAll || (canRun && session.metadata.created_by_id === identity.id);
}
