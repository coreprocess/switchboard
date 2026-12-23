import { makeStyles, tokens } from '@fluentui/react-components';
import type { Agent } from '@this/switchboard-api/types.ts';
import type { ReactNode } from 'react';
import type { Branch } from './crewTree.ts';

const useStyles = makeStyles({
    list: { listStyleType: 'none', margin: 0, padding: 0, display: 'flex', flexDirection: 'column' },
    below: { marginLeft: '9px', paddingLeft: '14px', borderLeft: `1px solid ${tokens.colorNeutralStroke1}` },
});

type Props = { tree: Branch; render: (agent: Agent) => ReactNode };

function Branches({ branches, render, className }: Pick<Props, 'render'> & { branches: Branch[]; className: string }) {
    const styles = useStyles();
    return (
        <ul className={className}>
            {branches.map(({ agent, children }) => (
                <li key={agent.id}>
                    {render(agent)}
                    {children.length > 0 && (
                        <div className={styles.below}>
                            <Branches branches={children} render={render} className={styles.list} />
                        </div>
                    )}
                </li>
            ))}
        </ul>
    );
}

/** A crew: its lead, and below every agent those it started. */
export function AgentTree({ tree, render }: Props) {
    return <Branches branches={[tree]} render={render} className={useStyles().list} />;
}
