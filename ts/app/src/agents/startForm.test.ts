import { expect, test } from 'vitest';
import { FREE, NEW_START, startProblem, toStart, withProfession } from './startForm.ts';

const FORM = { ...NEW_START, profession: 'prof_1', text: ' Look at the logs ' };

test('an agent of a profession starts with nothing but what was chosen', () => {
    expect(JSON.parse(JSON.stringify(toStart(FORM, 'space_1', ['file_1'])))).toEqual({
        space_id: 'space_1',
        source: { type: 'profession', profession_id: 'prof_1' },
        deviations: {},
        message: { text: 'Look at the logs', file_ids: ['file_1'] },
    });
    const chosen = {
        ...FORM,
        name: 'Night',
        deviations: { model: 'sol' },
        override: { ...FORM.override, kind: 'unlimited' as const },
    };
    expect(toStart(chosen, 'space_1', [])).toMatchObject({
        name: 'Night',
        deviations: { model: 'sol' },
        budget: { type: 'unlimited' },
    });
});

test('another profession brings its own setup and its own budget', () => {
    for (const kind of ['unlimited', 'limited'] as const) {
        const override = { ...FORM.override, kind, amount: '5' };
        const chosen = { ...FORM, name: 'Night', deviations: { model: 'sol' }, override };
        const switched = withProfession(chosen, 'prof_2');
        expect(switched).toMatchObject({ name: 'Night', text: FORM.text });
        expect(toStart(switched, 'space_1', [])).toMatchObject({
            source: { type: 'profession', profession_id: 'prof_2' },
            deviations: {},
            budget: undefined,
        });
    }
});

test('an agent without a profession brings its complete setup', () => {
    const setup = { ...FORM.setup, environment_id: 'env_1', model: { id: 'sol' } };
    const free = { ...FORM, profession: FREE, name: 'Free', setup, limit: { amount: '5', period: 'day' as const } };
    expect(toStart(free, 'space_1', [])).toMatchObject({
        source: { type: 'own' },
        deviations: { environment_id: 'env_1', model: 'sol', skill_ids: { type: 'override', items: [] } },
        budget: { type: 'limited', max_list_cost_usd: 5, period: 'day' },
    });
    expect(startProblem({ ...free, name: '' }, 0)).toContain('name');
    expect(startProblem({ ...free, setup: FORM.setup }, 0)).toContain('environment');
    expect(startProblem(free, 0)).toBeUndefined();
});

test('there has to be a profession, and something to do', () => {
    expect(startProblem(NEW_START, 0)).toContain('profession');
    expect(startProblem({ ...FORM, text: ' ' }, 0)).toContain('should do');
    expect(startProblem({ ...FORM, text: ' ' }, 1)).toBeUndefined();
    expect(startProblem(FORM, 0)).toBeUndefined();
});
