import { answer } from '@this/switchboard-api/client.ts';
import type { ModelView } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { api } from '../api.ts';
import { FormDialog } from '../ui/FormDialog.tsx';
import { AreaField, type Choice, ChoiceField } from '../ui/fields.tsx';

/** 1 is the strongest league. */
const LEAGUES: Choice<string>[] = [
    { value: '', label: 'Not said' },
    ...['1', '2', '3', '4', '5', '6', '7', '8', '9'].map((league) => ({ value: league, label: league })),
];

/** What admins say about a model; agents and people read it when they choose one. */
export function NoteDialog({ model, onClose }: { model: ModelView; onClose: () => void }) {
    const [league, setLeague] = useState(model.league ? String(model.league) : '');
    const [strengths, setStrengths] = useState(model.strengths ?? '');
    return (
        <FormDialog
            title={`About ${model.id}`}
            submitLabel="Save"
            submit={() => {
                const params = { path: { id: model.id } };
                const body = {
                    league: league === '' ? undefined : Number(league),
                    strengths: strengths.trim() || undefined,
                };
                return answer(api.PUT('/v1/models/{id}/note', { params, body }));
            }}
            onClose={onClose}
        >
            <ChoiceField
                label="League"
                hint="How strong the model is; 1 is the strongest league."
                choices={LEAGUES}
                value={league}
                onChange={setLeague}
            />
            <AreaField
                label="Strengths"
                hint="What the model is good at. Agents read this when they choose a model for a subagent."
                value={strengths}
                onChange={setStrengths}
            />
        </FormDialog>
    );
}
