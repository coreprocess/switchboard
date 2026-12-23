import { useQuery } from '@tanstack/react-query';
import type { Agent, CrewView, ProfessionSummary } from '@this/switchboard-api/types.ts';
import { modelText } from '../models/words.ts';
import { agentSetupQuery, environmentsQuery, professionsQuery } from '../queries.ts';
import { useCan, useSpace } from '../spaces/SpaceContext.ts';
import { CopyableId } from '../ui/CopyableId.tsx';
import { Facts } from '../ui/Facts.tsx';
import { formatMoment } from '../ui/format.ts';
import { TextLink } from '../ui/TextLink.tsx';
import { originText } from './origins.ts';

type Props = {
    agent: Agent;
    crew: CrewView | undefined;
    /** The model of its last request; everyone who reads the conversation can see that one. */
    lastModel: string | undefined;
};

/** Where its setup comes from: a profession, or the agent that started it. */
function originFact(agent: Agent, crew: Agent[], professions: ProfessionSummary[], canConfigure: boolean) {
    const { source, caller_id } = agent;
    const origin = originText(agent, crew, professions);
    if (source.type === 'caller') {
        const caller = crew.find(({ id }) => id === caller_id);
        return {
            label: 'Inherits from',
            value: caller ? <TextLink to={`/agents/${caller.id}`}>{caller.name}</TextLink> : origin,
        };
    }
    const canOpen = canConfigure && source.type === 'profession';
    return {
        label: 'Profession',
        value: canOpen ? <TextLink to={`/professions/${source.profession_id}`}>{origin}</TextLink> : origin,
    };
}

/** What the agent is, and what it works with. */
export function AgentFacts({ agent, crew, lastModel }: Props) {
    const space = useSpace();
    const canConfigure = useCan('configure');
    const professions = useQuery(professionsQuery(space.id)).data ?? [];
    const setup = useQuery({ ...agentSetupQuery(agent.id), enabled: canConfigure }).data?.setup;
    const environments = useQuery({ ...environmentsQuery(space.id), enabled: canConfigure }).data ?? [];
    const origin = originFact(agent, crew?.agents ?? [], professions, canConfigure);
    const model = setup ? modelText(setup.model) : lastModel;
    const environment = setup && environments.find(({ id }) => id === setup.environment_id);
    return (
        <Facts
            facts={[
                origin,
                model !== undefined && { label: 'Model', value: model },
                setup && {
                    label: 'Environment',
                    value: (
                        <TextLink to={`/environments/${setup.environment_id}`}>
                            {environment?.name ?? setup.environment_id}
                        </TextLink>
                    ),
                },
                { label: 'Crew started by', value: agent.started_by?.name ?? 'An integration' },
                { label: 'Started', value: formatMoment(agent.created_at) },
                { label: 'Agent ID', value: <CopyableId id={agent.id} /> },
            ]}
        />
    );
}
