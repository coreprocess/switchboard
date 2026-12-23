import { ChoiceField, TextField } from '../ui/fields.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { type BudgetDraft, budgetProblem, type OverrideDraft, PERIODS } from './budget.ts';

type Props = { value: BudgetDraft; onChange: (value: BudgetDraft) => void; hint?: string };

/** How much a crew may cost at list prices, and for how long that is meant. */
export function BudgetFields({ value, onChange, hint }: Props) {
    const { row } = useLayoutStyles();
    return (
        <div className={row}>
            <TextField
                label="At most, in US dollars"
                type="number"
                contentBefore="$"
                hint={hint}
                problem={budgetProblem(value)}
                value={value.amount}
                onChange={(amount) => onChange({ ...value, amount })}
            />
            <ChoiceField
                label="Period"
                choices={PERIODS}
                value={value.period}
                onChange={(period) => onChange({ ...value, period })}
            />
        </div>
    );
}

type OverrideProps = {
    /** Whether the lead has a profession, whose budget can count. */
    hasProfession: boolean;
    value: OverrideDraft;
    onChange: (value: OverrideDraft) => void;
};

/** Which budget counts for a crew. */
export function OverrideFields({ hasProfession, value, onChange }: OverrideProps) {
    return (
        <>
            <ChoiceField
                label="Budget of the crew"
                choices={[
                    { value: 'inherited' as const, label: 'That of its lead’s profession' },
                    { value: 'limited' as const, label: 'A budget of its own' },
                    { value: 'unlimited' as const, label: 'No limit' },
                ].filter(({ value: kind }) => hasProfession || kind !== 'inherited')}
                value={value.kind}
                onChange={(kind) => onChange({ ...value, kind })}
            />
            {value.kind === 'limited' && (
                <BudgetFields value={value.limit} onChange={(limit) => onChange({ ...value, limit })} />
            )}
        </>
    );
}
