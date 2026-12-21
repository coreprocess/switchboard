import type { Identity } from '@this/switchboard-api/types.ts';
import { createContext, useContext } from 'react';
import type { SignIn } from './signIn.ts';

type Person = { identity: Identity; signIn: SignIn };

export const SignInContext = createContext<Person | undefined>(undefined);

export function usePerson(): Person {
    const person = useContext(SignInContext);
    if (person === undefined) {
        throw new Error('Nobody is signed in here.');
    }
    return person;
}

/** Administrators may do everything in every workspace, and a few things only they may do. */
export function useIsAdmin(): boolean {
    return usePerson().identity.role === 'admin';
}
