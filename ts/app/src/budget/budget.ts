// A budget while someone writes it: the amount is a text until it is saved.

import type { Budget, BudgetOverride, BudgetPeriod } from '@this/switchboard-api/types.ts';
import type { Choice } from '../ui/fields.tsx';
import { formatUsd } from '../ui/format.ts';

export const PERIODS: Choice<BudgetPeriod>[] = [
    { value: 'total', label: 'In total' },
    { value: 'day', label: 'Per day' },
    { value: 'week', label: 'Per week' },
    { value: 'month', label: 'Per month' },
];

/** An empty amount means that there is no limit. */
export type BudgetDraft = { amount: string; period: BudgetPeriod };

export function toBudgetDraft(budget: Budget | null | undefined): BudgetDraft {
    return { amount: budget ? String(budget.max_list_cost_usd) : '', period: budget?.period ?? 'total' };
}

export function toBudget({ amount, period }: BudgetDraft): Budget | undefined {
    return amount.trim() === '' ? undefined : { max_list_cost_usd: Number(amount), period };
}

export function budgetProblem({ amount }: BudgetDraft): string | undefined {
    return amount.trim() === '' || Number(amount) > 0 ? undefined : 'The budget has to be more than 0 dollars';
}

/** “$5 per day”. */
export function budgetText({ max_list_cost_usd, period = 'total' }: Budget): string {
    const label = PERIODS.find(({ value }) => value === period)?.label ?? period;
    return `${formatUsd(max_list_cost_usd)} ${label.toLowerCase()}`;
}

/** The budget of a crew: that of its lead's profession, none at all, or one of its own. */
export type OverrideDraft = { kind: 'inherited' | BudgetOverride['type']; limit: BudgetDraft };

/** Without a profession there is nothing to inherit: no budget of its own means no limit. */
export function toOverrideDraft(override: BudgetOverride | null | undefined, hasProfession = true): OverrideDraft {
    return {
        kind: override?.type ?? (hasProfession ? 'inherited' : 'unlimited'),
        limit: toBudgetDraft(override?.type === 'limited' ? override : undefined),
    };
}

export function toOverride({ kind, limit }: OverrideDraft): BudgetOverride | null {
    if (kind === 'inherited') {
        return null;
    }
    const budget = toBudget(limit);
    return kind === 'limited' && budget !== undefined ? { type: 'limited', ...budget } : { type: 'unlimited' };
}

export function overrideProblem({ kind, limit }: OverrideDraft): string | undefined {
    if (kind !== 'limited') {
        return undefined;
    }
    return limit.amount.trim() === '' ? 'Say how much the budget is' : budgetProblem(limit);
}
