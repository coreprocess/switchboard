import { createContext, useContext } from 'react';

export const SessionIdContext = createContext<string | undefined>(undefined);

/** The session whose conversation is shown. Its files are read through it. */
export function useSessionId(): string {
    const id = useContext(SessionIdContext);
    if (id === undefined) {
        throw new Error('There is no session here.');
    }
    return id;
}
