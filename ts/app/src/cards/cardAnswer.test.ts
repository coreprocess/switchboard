import { expect, test } from 'vitest';
import { cardAnswer } from './cardAnswer.ts';

const CARD = {
    type: 'AdaptiveCard',
    body: [
        { type: 'Container', items: [{ type: 'Input.Text', id: 'why', label: 'Reason' }] },
        { type: 'Input.Toggle', id: 'now' },
        { type: 'Input.Text', id: 'note', label: 'Note' },
    ],
    actions: [
        { type: 'Action.Submit', title: 'Restart', data: { do: 'restart' } },
        { type: 'Action.Submit', title: 'Wait', data: { do: 'wait' } },
        { type: 'Action.Execute', title: 'Ask again', verb: 'again' },
    ],
};

test('names the button and what was entered', () => {
    expect(cardAnswer(CARD, { do: 'restart', why: 'It is slow.', now: 'true', note: '' })).toEqual({
        button: 'Restart',
        entered: [
            { name: 'Reason', value: 'It is slow.' },
            { name: 'now', value: 'true' },
        ],
    });
    expect(cardAnswer(CARD, { verb: 'again' }).button).toBe('Ask again');
});

test('names no button when several could have been it', () => {
    const actions = [
        { type: 'Action.Submit', title: 'Yes' },
        { type: 'Action.Submit', title: 'No' },
    ];
    expect(cardAnswer({ actions }, {}).button).toBeUndefined();
    expect(cardAnswer({ actions: actions.slice(1) }, {}).button).toBe('No');
    expect(cardAnswer(CARD, 'broken')).toEqual({ button: undefined, entered: [] });
});
