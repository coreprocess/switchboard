import type { Agent, Rights, SpaceView } from '@this/switchboard-api/types.ts';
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

type Started = Pick<Agent, 'started_by'>;

/** People who may start agents do with their own ones what they like; for those of others they need the right. */
function useOwnOr(right: Right, { started_by }: Started): boolean {
    const { identity } = usePerson();
    const canStart = useCanStart();
    const canAll = useCan(right);
    return canAll || (canStart && started_by?.id === identity.id);
}

export function useCanStart(): boolean {
    const canRun = useCan('run');
    const canConfigure = useCan('configure');
    return canRun || canConfigure;
}

/** Messages, stopping, answers to cards, decisions about calls, ending loops. */
export function useCanWrite(agent: Started): boolean {
    return useOwnOr('continue_all', agent);
}

export function useCanDelete(agent: Started): boolean {
    return useOwnOr('configure', agent);
}
