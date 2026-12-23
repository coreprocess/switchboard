// A profession while someone edits it: every field has a value, and the budget is text.

import type { ProfessionSpec, Setup } from '@this/switchboard-api/types.ts';
import { type BudgetDraft, budgetProblem, toBudget, toBudgetDraft } from '../budget/budget.ts';
import { DEVIATION_NAMES, EMPTY_SETUP, setupProblem } from '../setup/deviations.ts';

export type ProfessionForm = Required<Omit<Setup, 'system'>> & {
    name: string;
    description: string;
    system: string;
    budget: BudgetDraft;
};

const { effort: _effort, ...SETUP_NAMES } = DEVIATION_NAMES;

export const PROFESSION_NAMES: Record<keyof ProfessionForm, string> = {
    name: 'Name',
    description: 'Description',
    ...SETUP_NAMES,
    budget: 'Budget per crew',
};

export function toForm({ name, description, budget, ...setup }: ProfessionSpec): ProfessionForm {
    return {
        name,
        description: description ?? '',
        environment_id: setup.environment_id,
        model: setup.model,
        system: setup.system ?? '',
        skill_ids: setup.skill_ids ?? [],
        memory: setup.memory ?? [],
        profession_ids: setup.profession_ids ?? [],
        reachable_over_mcp: setup.reachable_over_mcp ?? false,
        reads_histories: setup.reads_histories ?? false,
        budget: toBudgetDraft(budget),
    };
}

export function toSpec({ name, description, system, budget, ...setup }: ProfessionForm): ProfessionSpec {
    return {
        ...setup,
        name: name.trim(),
        description: description.trim() || undefined,
        system: system.trim() === '' ? undefined : system,
        budget: toBudget(budget),
    };
}

export const NEW_PROFESSION = toForm({ name: '', ...EMPTY_SETUP });

/** What has to be corrected before the profession can be saved. */
export function professionProblem(form: ProfessionForm): string | undefined {
    if (form.name.trim() === '') {
        return 'Give it a name first';
    }
    return setupProblem(form) ?? budgetProblem(form.budget);
}
