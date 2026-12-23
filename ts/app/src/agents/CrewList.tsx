import { Badge, makeStyles, mergeClasses, tokens } from '@fluentui/react-components';
import type { CrewView } from '@this/switchboard-api/types.ts';
import { TextLink } from '../ui/TextLink.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { AgentTree } from './AgentTree.tsx';
import { toTree } from './crewTree.ts';
import { StatusBadge } from './StatusBadge.tsx';
import { countText } from './words.ts';

const useStyles = makeStyles({
    agent: { padding: '3px 0' },
    current: { fontWeight: tokens.fontWeightSemibold },
    task: { overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' },
});

/** The crew of the agent that is shown, in short. */
export function CrewList({ view, currentId }: { view: CrewView; currentId: string }) {
    const styles = useStyles();
    const { rowCentered, small } = useLayoutStyles();
    const tree = toTree(view);
    if (tree === undefined) {
        return null;
    }
    return (
        <AgentTree
            tree={tree}
            render={(agent) => (
                <div className={styles.agent}>
                    <div className={rowCentered}>
                        {agent.id === currentId ? (
                            <span className={styles.current} aria-current="page">
                                {agent.name}
                            </span>
                        ) : (
                            <TextLink to={`/agents/${agent.id}`}>{agent.name}</TextLink>
                        )}
                        <StatusBadge agent={agent} />
                        {agent.waiting_approvals > 0 && (
                            <Badge appearance="filled" color="warning">
                                {countText(agent.waiting_approvals, 'approval')}
                            </Badge>
                        )}
                    </div>
                    {agent.id !== currentId && (
                        <div className={mergeClasses(small, styles.task)} title={agent.task}>
                            {agent.task}
                        </div>
                    )}
                </div>
            )}
        />
    );
}
