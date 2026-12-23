import { Button, makeStyles, tokens } from '@fluentui/react-components';
import { useQuery } from '@tanstack/react-query';
import type { CrewView } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { budgetText } from '../budget/budget.ts';
import { professionsQuery } from '../queries.ts';
import { useCan, useSpace } from '../spaces/SpaceContext.ts';
import { formatUsd } from '../ui/format.ts';
import { AgentLine } from './AgentLine.tsx';
import { AgentTree } from './AgentTree.tsx';
import { foldIdle, toTree } from './crewTree.ts';
import { modelOf, originText } from './origins.ts';

const useStyles = makeStyles({
    card: {
        padding: '8px 16px',
        border: `1px solid ${tokens.colorNeutralStroke2}`,
        borderRadius: tokens.borderRadiusXLarge,
        backgroundColor: tokens.colorNeutralBackground1,
        minWidth: 0,
    },
});

/** A crew in the list: its agents as a tree, large ones without those that have nothing to do. */
export function CrewCard({ view }: { view: CrewView }) {
    const styles = useStyles();
    const [isComplete, setIsComplete] = useState(false);
    const canConfigure = useCan('configure');
    const professions = useQuery(professionsQuery(useSpace().id)).data ?? [];
    const { crew, agents } = view;
    const whole = toTree(view);
    if (whole === undefined) {
        return null;
    }
    const folded = foldIdle(whole);
    const { tree, hidden } = isComplete ? { tree: whole, hidden: 0 } : folded;
    const cost = [
        crew.started_by && `started by ${crew.started_by.name}`,
        crew.budget
            ? `${formatUsd(crew.spent_usd)} of ${budgetText(crew.budget)}`
            : crew.usage.list_cost_usd > 0 && formatUsd(crew.usage.list_cost_usd),
    ].filter(Boolean);
    return (
        <article className={styles.card} aria-label={`Crew of ${whole.agent.name}`}>
            <AgentTree
                tree={tree}
                render={(agent) => (
                    <AgentLine
                        agent={agent}
                        origin={originText(agent, agents, professions)}
                        // without the right the server leaves out how an agent differs, so its model is not known
                        model={canConfigure ? modelOf(agent, agents, professions) : undefined}
                        more={agent.id === crew.lead_id && cost.length > 0 && ` · ${cost.join(' · ')}`}
                    />
                )}
            />
            {folded.hidden > 0 && (
                <Button size="small" appearance="subtle" onClick={() => setIsComplete(!isComplete)}>
                    {hidden > 0 ? `Show ${hidden} more that sleep` : 'Hide those that sleep'}
                </Button>
            )}
        </article>
    );
}
