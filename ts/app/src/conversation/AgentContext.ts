import { createContext, useContext } from 'react';

export const AgentIdContext = createContext<string | undefined>(undefined);

/** The agent whose conversation is shown. Its files are read through it. */
export function useAgentId(): string {
    const id = useContext(AgentIdContext);
    if (id === undefined) {
        throw new Error('There is no agent here.');
    }
    return id;
}
