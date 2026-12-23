import { answer } from '@this/switchboard-api/client.ts';
import type { Crew } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { api } from '../api.ts';
import { OverrideFields } from '../budget/BudgetFields.tsx';
import { overrideProblem, toOverride, toOverrideDraft } from '../budget/budget.ts';
import { FormDialog } from '../ui/FormDialog.tsx';

type Props = { crew: Crew; hasProfession: boolean; onClose: () => void };

/** Gives a crew a budget of its own, or that of the profession again. */
export function BudgetDialog({ crew, hasProfession, onClose }: Props) {
    const [draft, setDraft] = useState(() => toOverrideDraft(crew.budget_override, hasProfession));
    return (
        <FormDialog
            title="Budget of the crew"
            submitLabel="Save"
            submit={async () => {
                const problem = overrideProblem(draft);
                if (problem !== undefined) {
                    throw new Error(problem);
                }
                const params = { path: { id: crew.id } };
                return answer(api.PUT('/v1/crews/{id}/budget', { params, body: { budget: toOverride(draft) } }));
            }}
            onClose={onClose}
        >
            <OverrideFields hasProfession={hasProfession} value={draft} onChange={setDraft} />
        </FormDialog>
    );
}
