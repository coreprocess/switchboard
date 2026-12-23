// The setup of an agent while someone changes it, with its name. An agent that inherits says how it differs; one without
// a source names everything.

import type { AgentUpdate, Deviations, Setup } from '@this/switchboard-api/types.ts';
import { completeDeviations, DEVIATION_NAMES } from './deviations.ts';

type DeviationForm = { name: string } & Deviations;
type OwnForm = { name: string } & Setup;

export const DEVIATION_FORM_NAMES: Record<keyof DeviationForm, string> = { name: 'Name', ...DEVIATION_NAMES };

const { effort: _effort, ...SETUP_NAMES } = DEVIATION_NAMES;
export const OWN_FORM_NAMES: Record<keyof OwnForm, string> = { name: 'Name', ...SETUP_NAMES };

/** Every field in one order, and nothing instead of `null`, so that equal setups look equal. */
export function toDeviationForm(name: string, deviations: Deviations): DeviationForm {
    return {
        name,
        environment_id: deviations.environment_id ?? undefined,
        model: deviations.model ?? undefined,
        effort: deviations.effort ?? undefined,
        system: deviations.system ?? undefined,
        skill_ids: deviations.skill_ids ?? undefined,
        memory: deviations.memory ?? undefined,
        profession_ids: deviations.profession_ids ?? undefined,
        reachable_over_mcp: deviations.reachable_over_mcp ?? undefined,
        reads_histories: deviations.reads_histories ?? undefined,
    };
}

export function toOwnForm(name: string, setup: Setup): OwnForm {
    return {
        name,
        environment_id: setup.environment_id,
        model: setup.model,
        system: setup.system ?? '',
        skill_ids: setup.skill_ids ?? [],
        memory: setup.memory ?? [],
        profession_ids: setup.profession_ids ?? [],
        reachable_over_mcp: setup.reachable_over_mcp ?? false,
        reads_histories: setup.reads_histories ?? false,
    };
}

export function deviationUpdate({ name, ...deviations }: DeviationForm, based_on: number): AgentUpdate {
    return { based_on, name: name.trim(), deviations };
}

export function ownUpdate({ name, ...setup }: OwnForm, based_on: number): AgentUpdate {
    return { based_on, name: name.trim(), deviations: completeDeviations(setup) };
}

export function nameProblem({ name }: { name: string }): string | undefined {
    return name.trim() === '' ? 'Give it a name first' : undefined;
}
