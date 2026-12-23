import type { Effort, ModelChoice, ModelView, Processing } from '@this/switchboard-api/types.ts';
import type { Choice } from '../ui/fields.tsx';

/** Azure regions inside the European Union. */
const EU_REGIONS = new Set([
    'austriaeast',
    'belgiumcentral',
    'denmarkeast',
    'francecentral',
    'francesouth',
    'germanynorth',
    'germanywestcentral',
    'italynorth',
    'northeurope',
    'polandcentral',
    'spaincentral',
    'swedencentral',
    'swedensouth',
    'westeurope',
]);

export const PROVIDERS: Record<ModelView['provider'], string> = { anthropic: 'Anthropic', openai: 'OpenAI' };

export const EFFORTS: Choice<Effort>[] = [
    { value: 'low', label: 'Low' },
    { value: 'medium', label: 'Medium' },
    { value: 'high', label: 'High' },
    { value: 'xhigh', label: 'Extra high' },
    { value: 'max', label: 'Maximum' },
];

export function effortText(effort: Effort | null | undefined): string {
    return EFFORTS.find(({ value }) => value === effort)?.label ?? 'Model default';
}

/** A model and how much it thinks, for example “sol, effort high”. */
export function modelText({ id, effort }: ModelChoice): string {
    return effort ? `${id}, effort ${effortText(effort).toLowerCase()}` : id;
}

export function staysInEu(processing: Processing): boolean {
    return processing.type === 'eu' || (processing.type === 'region' && EU_REGIONS.has(processing.name));
}

/** Where a model processes requests, in words. */
export function processingText(processing: Processing): string {
    switch (processing.type) {
        case 'eu':
            return 'EU data zone';
        case 'us':
            return 'US data zone: processed outside the EU';
        case 'global':
            return 'Global: may be processed outside the EU';
        case 'region':
            return staysInEu(processing)
                ? `Region ${processing.name}`
                : `Region ${processing.name}: not known to be in the EU`;
    }
}
