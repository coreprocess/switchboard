// What someone chose for a new agent, and the request that starts it.

import type { CrewStart, Deviations, Setup } from '@this/switchboard-api/types.ts';
import {
    type BudgetDraft,
    budgetProblem,
    type OverrideDraft,
    overrideProblem,
    toBudget,
    toBudgetDraft,
    toOverride,
    toOverrideDraft,
} from '../budget/budget.ts';
import { completeDeviations, EMPTY_SETUP, setupProblem } from '../setup/deviations.ts';

/** In place of a profession: everything is chosen here. */
export const FREE = 'free';

export type StartForm = {
    /** The ID of a profession, `FREE`, or nothing yet. */
    profession: string;
    name: string;
    text: string;
    /** How the agent differs from its profession. */
    deviations: Deviations;
    /** What an agent without a profession works with. */
    setup: Setup;
    /** The budget of the crew, instead of that of the profession. */
    override: OverrideDraft;
    /** The budget of a crew whose lead has no profession. */
    limit: BudgetDraft;
};

export const NEW_START: StartForm = {
    profession: '',
    name: '',
    text: '',
    deviations: {},
    setup: EMPTY_SETUP,
    override: toOverrideDraft(null),
    limit: toBudgetDraft(null),
};

/** Another profession, or none: what differed from the old one, and the budget instead of its own, are gone with it. */
export function withProfession(form: StartForm, profession: string): StartForm {
    return { ...form, profession, deviations: NEW_START.deviations, override: NEW_START.override };
}

export function toStart(form: StartForm, space_id: string, file_ids: string[]): CrewStart {
    const common = { space_id, name: form.name.trim() || undefined, message: { text: form.text.trim(), file_ids } };
    if (form.profession === FREE) {
        const budget = toBudget(form.limit);
        return {
            ...common,
            source: { type: 'own' },
            deviations: completeDeviations(form.setup),
            budget: budget && { type: 'limited', ...budget },
        };
    }
    return {
        ...common,
        source: { type: 'profession', profession_id: form.profession },
        deviations: form.deviations,
        budget: toOverride(form.override) ?? undefined,
    };
}

/** What is missing before the agent can start. */
export function startProblem(form: StartForm, files: number): string | undefined {
    if (form.profession === '') {
        return 'Choose a profession first';
    }
    const isFree = form.profession === FREE;
    if (isFree && form.name.trim() === '') {
        return 'Give the agent a name first';
    }
    const problem = isFree ? (setupProblem(form.setup) ?? budgetProblem(form.limit)) : overrideProblem(form.override);
    if (problem !== undefined) {
        return problem;
    }
    return form.text.trim() === '' && files === 0 ? 'Write what the agent should do' : undefined;
}
