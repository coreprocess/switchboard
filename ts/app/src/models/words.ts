import type { ModelInfo, Processing } from '@this/switchboard-api/types.ts';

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

export const PROVIDERS: Record<ModelInfo['provider'], string> = { anthropic: 'Anthropic', openai: 'OpenAI' };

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
