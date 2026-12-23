// A profession as texts that can be compared line by line.

import type { ProfessionSpec } from '@this/switchboard-api/types.ts';
import { budgetText } from '../budget/budget.ts';
import { modelText } from '../models/words.ts';
import { PROFESSION_NAMES, type ProfessionForm, toForm, toSpec } from './professionForm.ts';

export type Part = keyof ProfessionForm;

const ALL_PARTS = Object.keys(PROFESSION_NAMES).filter((name): name is Part => name in PROFESSION_NAMES);

/** Names of environments, skills, memory stores and professions by their IDs. */
export type Names = ReadonlyMap<string, string>;

/** One part in words; IDs become names, and one thing stands on each line. */
export function partText(spec: ProfessionSpec, part: Part, names: Names): string {
    const form = toForm(spec);
    const nameOf = (id: string) => names.get(id) ?? id;
    switch (part) {
        case 'name':
        case 'description':
        case 'system':
            return form[part];
        case 'environment_id':
            return nameOf(form.environment_id);
        case 'model':
            return modelText(form.model);
        case 'skill_ids':
        case 'profession_ids':
            return form[part].map(nameOf).join('\n');
        case 'memory':
            return form.memory
                .map(({ memory_store_id, access, instructions }) => {
                    const store = `${nameOf(memory_store_id)}, ${access === 'read_only' ? 'read only' : 'read and write'}`;
                    return instructions ? `${store}: ${instructions}` : store;
                })
                .join('\n');
        case 'reachable_over_mcp':
        case 'reads_histories':
            return form[part] ? 'Yes' : 'No';
        case 'budget':
            return spec.budget ? budgetText(spec.budget) : 'No limit';
    }
}

export function changedParts(before: ProfessionSpec, after: ProfessionSpec): Part[] {
    const [old, current] = [toSpec(toForm(before)), toSpec(toForm(after))];
    return ALL_PARTS.filter((part) => JSON.stringify(old[part]) !== JSON.stringify(current[part]));
}
