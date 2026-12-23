import { useQueryClient } from '@tanstack/react-query';
import { type AffectedKind, affectedQuery } from '../queries.ts';
import { savingText } from './words.ts';

/** Asks the server who feels a change, right before it is saved. */
export function useSaveWarning(kind: AffectedKind, id: string): () => Promise<string | undefined> {
    const queries = useQueryClient();
    return async () => savingText(await queries.fetchQuery(affectedQuery(kind, id)));
}
