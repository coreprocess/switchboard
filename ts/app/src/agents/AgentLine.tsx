import { Badge, makeStyles, tokens } from '@fluentui/react-components';
import type { Agent } from '@this/switchboard-api/types.ts';
import type { ReactNode } from 'react';
import { Moment } from '../ui/Moment.tsx';
import { TextLink } from '../ui/TextLink.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { StatusBadge } from './StatusBadge.tsx';
import { countText } from './words.ts';

const useStyles = makeStyles({
    line: { display: 'flex', flexDirection: 'column', gap: '2px', padding: '6px 0', minWidth: 0 },
    name: { fontWeight: tokens.fontWeightSemibold, overflowWrap: 'anywhere' },
    task: { overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' },
});

type Props = {
    agent: Agent;
    origin: string;
    /** Absent when the person cannot see it. */
    model?: string;
    /** More about it, for example who started it. */
    more?: ReactNode;
};

/** One agent in a list: what it is, what it does, and what somebody should look at. */
export function AgentLine({ agent, origin, model, more }: Props) {
    const styles = useStyles();
    const { rowCentered, small } = useLayoutStyles();
    const { waiting_approvals: approvals, loops } = agent;
    const facts = [origin, model, ...agent.channels.map((name) => `channel ${name}`)];
    return (
        <div className={styles.line}>
            <div className={rowCentered}>
                <span className={styles.name}>
                    <TextLink to={`/agents/${agent.id}`}>{agent.name}</TextLink>
                </span>
                <StatusBadge agent={agent} />
                {approvals > 0 && (
                    <Badge appearance="filled" color="warning">
                        {countText(approvals, 'approval')} waiting
                    </Badge>
                )}
                {loops > 0 && (
                    <Badge appearance="outline" color="informative">
                        {countText(loops, 'loop')}
                    </Badge>
                )}
            </div>
            <div className={styles.task} title={agent.task}>
                {agent.task}
            </div>
            <div className={small}>
                {facts.filter((fact) => fact !== undefined).join(' · ')} · active <Moment time={agent.last_active_at} />
                {more}
            </div>
            {agent.blocked && <div className={small}>{agent.blocked.reason}</div>}
        </div>
    );
}
