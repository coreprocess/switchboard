// Where an agent has its setup from, in words.

import type { Agent, ProfessionSummary } from '@this/switchboard-api/types.ts';

type Professions = Pick<ProfessionSummary, 'id' | 'name' | 'model'>[];

function callerOf(agent: Agent, crew: Agent[]): Agent | undefined {
    return crew.find(({ id }) => id === agent.caller_id);
}

function professionOf({ source }: Agent, professions: Professions) {
    return source.type === 'profession' ? professions.find(({ id }) => id === source.profession_id) : undefined;
}

/** Its profession, or what it has instead of one. */
export function originText(agent: Agent, crew: Agent[], professions: Professions): string {
    switch (agent.source.type) {
        case 'profession':
            return professionOf(agent, professions)?.name ?? 'Unknown profession';
        case 'caller':
            return `Like ${callerOf(agent, crew)?.name ?? 'the agent that started it'}`;
        case 'own':
            return 'No profession';
    }
}

/** Where it inherits from, inside a sentence; nothing for an agent that inherits nothing. */
export function inheritedFrom(agent: Agent, crew: Agent[], professions: Professions): string | undefined {
    switch (agent.source.type) {
        case 'profession':
            return `the profession “${professionOf(agent, professions)?.name ?? agent.source.profession_id}”`;
        case 'caller':
            return `the agent “${callerOf(agent, crew)?.name ?? 'that started it'}”`;
        case 'own':
            return undefined;
    }
}

/**
 * The model it works with, for who sees its deviations: the first one named on the way to the end of its sources.
 * Nothing when that cannot be told.
 */
export function modelOf(agent: Agent, crew: Agent[], professions: Professions): string | undefined {
    if (agent.deviations.model) {
        return agent.deviations.model;
    }
    if (agent.source.type === 'caller') {
        const caller = callerOf(agent, crew);
        return caller && modelOf(caller, crew, professions);
    }
    return professionOf(agent, professions)?.model.id;
}
