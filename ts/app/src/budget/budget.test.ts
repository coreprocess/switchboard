import type { BudgetOverride } from '@this/switchboard-api/types.ts';
import { expect, test } from 'vitest';
import {
    budgetProblem,
    budgetText,
    overrideProblem,
    toBudget,
    toBudgetDraft,
    toOverride,
    toOverrideDraft,
} from './budget.ts';

test('a budget survives being edited, and an empty amount is none', () => {
    const budget = { max_list_cost_usd: 12.5, period: 'week' } as const;
    expect(toBudget(toBudgetDraft(budget))).toEqual(budget);
    expect(toBudget(toBudgetDraft(undefined))).toBeUndefined();
    expect(budgetText(budget)).toBe('$12.50 per week');
});

test('only positive amounts are budgets', () => {
    expect(budgetProblem({ amount: '', period: 'total' })).toBeUndefined();
    expect(budgetProblem({ amount: '3', period: 'total' })).toBeUndefined();
    for (const amount of ['0', '-1', 'much']) {
        expect(budgetProblem({ amount, period: 'total' })).toContain('more than 0');
    }
});

test('a crew follows the profession, has no limit or its own', () => {
    const overrides: (BudgetOverride | null)[] = [
        null,
        { type: 'unlimited' },
        { type: 'limited', max_list_cost_usd: 5, period: 'day' },
    ];
    for (const override of overrides) {
        expect(toOverride(toOverrideDraft(override))).toEqual(override);
    }
    expect(toOverrideDraft(null, false).kind).toBe('unlimited');
    expect(overrideProblem({ kind: 'limited', limit: { amount: ' ', period: 'day' } })).toContain('how much');
    expect(overrideProblem({ kind: 'unlimited', limit: { amount: '', period: 'day' } })).toBeUndefined();
});
