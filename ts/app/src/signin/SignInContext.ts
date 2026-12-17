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

/** Only administrators change definitions; everyone works with sessions. */
export function useIsAdmin(): boolean {
    return usePerson().identity.role === 'admin';
}
