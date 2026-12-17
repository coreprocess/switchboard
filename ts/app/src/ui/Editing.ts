import { createContext, useContext } from 'react';

/** Whether the fields below can be changed, or only read. */
export const EditingContext = createContext(true);

export function useIsEditing(): boolean {
    return useContext(EditingContext);
}
