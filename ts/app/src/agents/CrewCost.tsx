import { Button, makeStyles, ProgressBar } from '@fluentui/react-components';
import { EditRegular } from '@fluentui/react-icons';
import type { Crew, CrewView } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { budgetText } from '../budget/budget.ts';
import { formatCompact, formatCount, formatUsd, inputTokens } from '../ui/format.ts';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { BudgetDialog } from './BudgetDialog.tsx';

/** From this share on the bar warns. */
const ALMOST = 0.8;

const useStyles = makeStyles({ bar: { marginTop: '6px' }, edit: { alignSelf: 'flex-start' } });

function Spent({ crew }: { crew: Crew }) {
    const styles = useStyles();
    const { budget, spent_usd: spent, budget_override: override } = crew;
    const { small } = useLayoutStyles();
    if (!budget) {
        return (
            <div>
                {formatUsd(crew.usage.list_cost_usd)} so far
                <div className={small}>No budget{override && ', set for this crew'}</div>
            </div>
        );
    }
    const limit = budget.max_list_cost_usd;
    return (
        <div>
            {formatUsd(spent)} of {budgetText(budget)}
            <ProgressBar
                className={styles.bar}
                aria-label="Share of the budget that is used"
                value={Math.min(spent / limit, 1)}
                color={spent >= limit ? 'error' : spent >= limit * ALMOST ? 'warning' : 'brand'}
            />
            <div className={small}>
                {override ? 'Set for this crew' : 'From the profession of the lead'}
                {budget.period !== 'total' && ` · ${formatUsd(crew.usage.list_cost_usd)} since the crew began`}
            </div>
        </div>
    );
}

function Tokens({ crew: { usage } }: { crew: Crew }) {
    const { small } = useLayoutStyles();
    const cached = usage.cache_read_input_tokens;
    return (
        <div className={small}>
            <span title={formatCount(inputTokens(usage))}>{formatCompact(inputTokens(usage))}</span> tokens in
            {cached > 0 && ` (${formatCompact(cached)} cached)`},{' '}
            <span title={formatCount(usage.output_tokens)}>{formatCompact(usage.output_tokens)}</span> out
        </div>
    );
}

type Props = {
    view: CrewView;
    canChange: boolean;
};

/** What the whole crew cost at list prices, and what it may cost. */
export function CrewCost({ view: { crew, agents }, canChange }: Props) {
    const styles = useStyles();
    const { column } = useLayoutStyles();
    const [isEditing, setIsEditing] = useState(false);
    const lead = agents.find(({ id }) => id === crew.lead_id);
    return (
        <div className={column}>
            <Spent crew={crew} />
            <Tokens crew={crew} />
            {canChange && (
                <Button className={styles.edit} size="small" icon={<EditRegular />} onClick={() => setIsEditing(true)}>
                    Change the budget
                </Button>
            )}
            {isEditing && (
                <BudgetDialog
                    crew={crew}
                    hasProfession={lead?.source.type === 'profession'}
                    onClose={() => setIsEditing(false)}
                />
            )}
        </div>
    );
}
