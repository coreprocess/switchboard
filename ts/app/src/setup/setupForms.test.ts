import type { Setup } from '@this/switchboard-api/types.ts';
import { expect, test } from 'vitest';
import { deviationUpdate, nameProblem, ownUpdate, toDeviationForm, toOwnForm } from './setupForms.ts';

const SETUP: Setup = { environment_id: 'env_1', model: { id: 'sol' }, system: 'Watch.' };

test('only what differs is saved', () => {
    const form = toDeviationForm(' Night watch ', { model: 'sol', effort: null });
    expect(JSON.parse(JSON.stringify(deviationUpdate(form, 3)))).toEqual({
        based_on: 3,
        name: 'Night watch',
        deviations: { model: 'sol' },
    });
});

test('an agent without a source saves its complete setup', () => {
    const { based_on, deviations } = ownUpdate(toOwnForm('ops', SETUP), 3);
    expect(based_on).toBe(3);
    expect(deviations).toMatchObject({
        environment_id: 'env_1',
        model: 'sol',
        system: { type: 'override', text: 'Watch.' },
        skill_ids: { type: 'override', items: [] },
        reads_histories: false,
    });
});

test('equal deviations look equal, whatever is left out', () => {
    expect(toDeviationForm('ops', { effort: null, model: 'sol' })).toEqual(toDeviationForm('ops', { model: 'sol' }));
});

test('an agent needs a name', () => {
    expect(nameProblem({ name: 'ops' })).toBeUndefined();
    expect(nameProblem({ name: ' ' })).toContain('name');
});
