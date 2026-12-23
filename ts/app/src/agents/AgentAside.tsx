import { makeStyles, Subtitle2 } from '@fluentui/react-components';
import { useQuery } from '@tanstack/react-query';
import type { Agent } from '@this/switchboard-api/types.ts';
import type { ReactNode } from 'react';
import { crewQuery } from '../queries.ts';
import { useCan, useCanWrite } from '../spaces/SpaceContext.ts';
import { Loaded } from '../ui/Loaded.tsx';
import { AgentFacts } from './AgentFacts.tsx';
import { CrewCost } from './CrewCost.tsx';
import { CrewList } from './CrewList.tsx';
import { LoopList } from './LoopList.tsx';
import { PlaceList } from './PlaceList.tsx';

const useStyles = makeStyles({
    aside: { display: 'flex', flexDirection: 'column', gap: '24px' },
    title: { margin: '0 0 8px' },
});

function Part({ title, children }: { title: string; children: ReactNode }) {
    const styles = useStyles();
    return (
        <section aria-label={title}>
            <Subtitle2 as="h2" block className={styles.title}>
                {title}
            </Subtitle2>
            {children}
        </section>
    );
}

/** Everything about an agent beside its conversation. */
export function AgentAside({ agent, lastModel }: { agent: Agent; lastModel: string | undefined }) {
    const styles = useStyles();
    const crew = useQuery(crewQuery(agent.crew_id));
    const canWrite = useCanWrite(agent);
    const canConfigure = useCan('configure');
    return (
        <div className={styles.aside}>
            <Loaded query={crew}>
                {(view) => (
                    <>
                        <Part title="Crew">
                            <CrewList view={view} currentId={agent.id} />
                        </Part>
                        <Part title="Cost of the crew">
                            <CrewCost view={view} canChange={canConfigure} />
                        </Part>
                    </>
                )}
            </Loaded>
            <Part title="Loops">
                <LoopList agentId={agent.id} isStopped={agent.is_stopped} canEnd={canWrite} />
            </Part>
            <Part title="Channels and threads">
                <PlaceList agentId={agent.id} />
            </Part>
            <Part title="Agent">
                <AgentFacts agent={agent} crew={crew.data} lastModel={lastModel} />
            </Part>
        </div>
    );
}
