// What somebody chose on a card, for those who read the conversation later: the card itself keeps no answers.

import { isFields } from './safeCard.ts';

type CardAnswer = {
    /** What the button says; absent when the data does not tell which one it was. */
    button?: string;
    /** What was entered, as the card calls it. */
    entered: { name: string; value: string }[];
};

/** Everything inside the card that has a type. */
function elementsOf(value: unknown): Record<string, unknown>[] {
    if (Array.isArray(value)) {
        return value.flatMap(elementsOf);
    }
    if (!isFields(value)) {
        return [];
    }
    const within = Object.entries(value).flatMap(([name, part]) => (name === 'data' ? [] : elementsOf(part)));
    return typeof value.type === 'string' ? [value, ...within] : within;
}

function text(value: unknown): string {
    return typeof value === 'string' ? value : JSON.stringify(value);
}

/** What the action sends along by itself. */
function ownData({ type, verb, data }: Record<string, unknown>): Record<string, unknown> {
    return { ...(type === 'Action.Execute' && verb ? { verb } : {}), ...(isFields(data) ? data : {}) };
}

export function cardAnswer(content: unknown, data: unknown): CardAnswer {
    const sent = isFields(data) ? data : {};
    const elements = elementsOf(content);
    const actions = elements
        .filter(({ type }) => type === 'Action.Submit' || type === 'Action.Execute')
        .map((action) => ({ title: action.title, own: ownData(action) }))
        .filter(({ own }) => Object.entries(own).every(([name, value]) => text(sent[name]) === text(value)))
        .sort((one, other) => Object.keys(other.own).length - Object.keys(one.own).length);
    const [chosen, next] = actions;
    const isClear = chosen && (!next || Object.keys(next.own).length < Object.keys(chosen.own).length);
    const inputs = elements.filter(({ type, id }) => text(type).startsWith('Input.') && typeof id === 'string');
    return {
        button: isClear && typeof chosen.title === 'string' ? chosen.title : undefined,
        entered: inputs.flatMap(({ id, label }) => {
            const value = sent[text(id)];
            const isEmpty = value === undefined || value === null || value === '';
            return isEmpty ? [] : [{ name: typeof label === 'string' ? label : text(id), value: text(value) }];
        }),
    };
}
