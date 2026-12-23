import { useQuery } from '@tanstack/react-query';
import { modelsQuery } from '../queries.ts';
import type { Choice } from '../ui/fields.tsx';
import { PROVIDERS, processingText } from './words.ts';

/** The deployed models to choose from. `chosen` stays visible, also when it is not deployed or the list did not load. */
export function useModelChoices(chosen: string | undefined): Choice<string>[] {
    const models = useQuery(modelsQuery).data;
    const choices = (models ?? []).map(({ id, provider, processing }) => ({
        value: id,
        label: `${id} – ${PROVIDERS[provider]}, ${processingText(processing)}`,
    }));
    if (!chosen || choices.some(({ value }) => value === chosen)) {
        return choices;
    }
    return [{ value: chosen, label: models === undefined ? chosen : `${chosen} (not deployed)` }, ...choices];
}
