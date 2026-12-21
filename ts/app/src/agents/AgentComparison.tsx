import { makeStyles, Subtitle2 } from '@fluentui/react-components';
import { useQuery } from '@tanstack/react-query';
import type { AgentSpec } from '@this/switchboard-api/types.ts';
import { agentsQuery, skillsQuery } from '../queries.ts';
import { useSpace } from '../spaces/SpaceContext.ts';
import { DiffView } from '../ui/DiffView.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { changedParts, PART_NAMES, type Part, partText } from './agentParts.ts';

const useStyles = makeStyles({ title: { margin: '8px 0 6px' } });

type Props = { before: AgentSpec; after: AgentSpec /** Only these; all that changed when absent. */; parts?: Part[] };

/** What differs between two definitions of an agent, part by part. */
export function AgentComparison({ before, after, parts = changedParts(before, after) }: Props) {
    const styles = useStyles();
    const { quiet } = useLayoutStyles();
    const space = useSpace();
    const skills = useQuery(skillsQuery(space.id)).data ?? [];
    const agents = useQuery(agentsQuery(space.id, true)).data ?? [];
    const names = new Map([...skills, ...agents].map(({ id, name }) => [id, name]));
    if (parts.length === 0) {
        return <p className={quiet}>Both are the same.</p>;
    }
    return parts.map((part) => (
        <section key={part} aria-label={PART_NAMES[part]}>
            <Subtitle2 as="h3" block className={styles.title}>
                {PART_NAMES[part]}
            </Subtitle2>
            <DiffView before={partText(before, part, names)} after={partText(after, part, names)} />
        </section>
    ));
}
