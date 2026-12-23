import { type QueryClient, useQuery } from '@tanstack/react-query';
import type { Affected } from '@this/switchboard-api/types.ts';
import type { ReactNode } from 'react';
import { type AffectedKind, affectedQuery } from '../queries.ts';
import { errorText } from '../ui/ErrorMessage.tsx';
import { affectedText } from './words.ts';

function Consequence({ affected, children }: { affected: Affected; children: ReactNode }) {
    const text = affectedText(affected) ?? 'nobody works with it now.';
    return (
        <>
            <strong>{text.charAt(0).toUpperCase() + text.slice(1)}</strong> {children}
        </>
    );
}

/** What a `ConfirmButton` says before something is deleted or replaced: who works with it, and what that means. */
export async function affectedNote(queries: QueryClient, kind: AffectedKind, id: string, consequence: ReactNode) {
    const affected = await queries.fetchQuery(affectedQuery(kind, id));
    return <Consequence affected={affected}>{consequence}</Consequence>;
}

type Props = {
    kind: AffectedKind;
    id: string;
    /** What happens, whoever works with it. */
    children: ReactNode;
};

/** Tells beside a form who works with what is changed there. */
export function AffectedNote({ kind, id, children }: Props) {
    const affected = useQuery(affectedQuery(kind, id));
    if (affected.error !== null) {
        return (
            <>
                Who works with it could not be loaded: {errorText(affected.error)} {children}
            </>
        );
    }
    if (affected.data === undefined) {
        return <>Looking who works with it…</>;
    }
    return <Consequence affected={affected.data}>{children}</Consequence>;
}
