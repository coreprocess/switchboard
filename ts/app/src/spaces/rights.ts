import type { Rights } from '@this/switchboard-api/types.ts';
import type { Right } from './SpaceContext.ts';

/** The rights in the order people read them, with what each one allows. */
export const RIGHTS: { right: Right; label: string; allows: string }[] = [
    { right: 'run', label: 'Run agents', allows: 'start sessions, and read, continue and end one’s own' },
    { right: 'read_all', label: 'Read everything', allows: 'read every session with its files, and the memory' },
    {
        right: 'continue_all',
        label: 'Continue everything',
        allows: 'write to the sessions of others, interrupt and end them',
    },
    {
        right: 'configure',
        label: 'Configure',
        allows: 'change agents, environments, vaults, skills, memory and deployments, and delete sessions',
    },
];

/** The rights after one of them was given or taken: writing to all sessions comes with reading them. */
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
