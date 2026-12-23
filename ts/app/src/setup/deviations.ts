// How an agent's setup differs from what it inherits. A field that is absent is inherited. The server puts both
// together the same way (`Setup::with`); here it shows what comes out of a change before it is saved.

import type { Deviations, Effort, MemoryRef, Setup } from '@this/switchboard-api/types.ts';

type TextChange = NonNullable<Deviations['system']>;
type ChangeType = NonNullable<Deviations['skill_ids']>['type'];
/** A change of a list; the API has one type for each kind of entry. */
type ListChange<T> = { type: ChangeType; items: T[] };
export type Mode = 'inherit' | ChangeType;

/** Every field a setup can differ in, with what people call it. */
export const DEVIATION_NAMES: Record<keyof Deviations, string> = {
    environment_id: 'Environment',
    model: 'Model',
    effort: 'Effort',
    system: 'System prompt',
    skill_ids: 'Skills',
    memory: 'Memory',
    profession_ids: 'Professions it may start',
    reachable_over_mcp: 'Reachable over MCP',
    reads_histories: 'May read histories of the crew',
};

export const itself = (id: string) => id;
export const storeOf = ({ memory_store_id }: MemoryRef) => memory_store_id;

export function modeOf(change: { type: ChangeType } | null | undefined): Mode {
    return change?.type ?? 'inherit';
}

/** The text that counts; an added one follows the inherited one. */
export function changedText(inherited: string, change: TextChange | null | undefined): string {
    if (!change) {
        return inherited;
    }
    return change.type === 'override' || inherited.trim() === '' ? change.text : `${inherited}\n\n${change.text}`;
}

/** The entries that count; for something that is inherited, too, the own entry does. */
export function changedList<T>(
    inherited: T[],
    change: ListChange<T> | null | undefined,
    key: (item: T) => string
): T[] {
    if (!change || change.type === 'override') {
        return change?.items ?? inherited;
    }
    const own = new Map(change.items.map((item) => [key(item), item]));
    const kept = inherited.map((item) => own.get(key(item)) ?? item);
    const known = new Set(inherited.map(key));
    return [...kept, ...change.items.filter((item) => !known.has(key(item)))];
}

/** Another way of differing, which begins with as much as possible of what counts now. */
export function textWithMode(inherited: string, change: TextChange | null | undefined, mode: Mode) {
    if (mode === modeOf(change)) {
        return change ?? undefined;
    }
    switch (mode) {
        case 'inherit':
            return undefined;
        case 'override':
            return { type: mode, text: changedText(inherited, change) };
        case 'extend': {
            const text = change?.text ?? '';
            return {
                type: mode,
                text: inherited !== '' && text.startsWith(inherited) ? text.slice(inherited.length).trim() : text,
            };
        }
    }
}

export function listWithMode<T>(
    inherited: T[],
    change: ListChange<T> | null | undefined,
    mode: Mode,
    key: (item: T) => string
): ListChange<T> | undefined {
    if (mode === modeOf(change)) {
        return change ?? undefined;
    }
    switch (mode) {
        case 'inherit':
            return undefined;
        case 'override':
            return { type: mode, items: changedList(inherited, change, key) };
        case 'extend': {
            const known = new Map(inherited.map((item) => [key(item), JSON.stringify(item)]));
            const own = change?.items.filter((item) => known.get(key(item)) !== JSON.stringify(item));
            return { type: mode, items: own ?? [] };
        }
    }
}

/** A complete setup as the deviations of an agent that inherits nothing. */
export function completeDeviations(setup: Setup): Deviations {
    return {
        environment_id: setup.environment_id,
        model: setup.model.id,
        effort: setup.model.effort,
        system: setup.system ? { type: 'override', text: setup.system } : undefined,
        skill_ids: { type: 'override', items: setup.skill_ids ?? [] },
        memory: { type: 'override', items: setup.memory ?? [] },
        profession_ids: { type: 'override', items: setup.profession_ids ?? [] },
        reachable_over_mcp: setup.reachable_over_mcp ?? false,
        reads_histories: setup.reads_histories ?? false,
    };
}

/** What an agent begins with that is assembled freely. */
export const EMPTY_SETUP: Setup = {
    environment_id: '',
    model: { id: '' },
    skill_ids: [],
    memory: [],
    profession_ids: [],
    reachable_over_mcp: false,
    reads_histories: false,
};

/** What is missing in a setup of one's own. */
export function setupProblem({ environment_id, model }: Pick<Setup, 'environment_id' | 'model'>): string | undefined {
    if (environment_id === '') {
        return 'Choose an environment first';
    }
    return model.id === '' ? 'Choose a model first' : undefined;
}
