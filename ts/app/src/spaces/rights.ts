import type { Rights } from '@this/switchboard-api/types.ts';
import type { Right } from './SpaceContext.ts';

/** The rights in the order people read them, with what each one allows. */
export const RIGHTS: { right: Right; label: string; allows: string }[] = [
    {
        right: 'run',
        label: 'Run agents',
        allows: 'start agents from the professions, and read, message, stop and delete one’s own',
    },
    {
        right: 'read_all',
        label: 'Read everything',
        allows: 'read every agent’s conversation with its files, and the memory',
    },
    {
        right: 'continue_all',
        label: 'Continue everything',
        allows: 'message and stop the agents of others, and decide what they may do',
    },
    {
        right: 'configure',
        label: 'Configure',
        allows: 'change professions, environments with their credentials, skills, memory, the setup of agents and budgets; start agents with any setup and budget, and delete those of others; to see the agents of others, “Read everything” is needed, too',
    },
];

/** Only the rights of a member. */
export const rightsOf = ({ run, read_all, continue_all, configure }: Rights): Rights => ({
    run,
    read_all,
    continue_all,
    configure,
});

/** The rights after one of them was given or taken: writing to all agents comes with reading them. */
export function withRight(rights: Rights, right: Right, isGiven: boolean): Rights {
    const changed = { ...rights, [right]: isGiven };
    if (right === 'continue_all' && isGiven) {
        return { ...changed, read_all: true };
    }
    return right === 'read_all' && !isGiven ? { ...changed, continue_all: false } : changed;
}

/** A member has at least one right; taking the last one away means removing them. */
export function isLastRight(rights: Rights, right: Right): boolean {
    return RIGHTS.every((other) => Boolean(rights[other.right]) === (other.right === right));
}
