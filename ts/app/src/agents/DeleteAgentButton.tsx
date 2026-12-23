import { DeleteRegular } from '@fluentui/react-icons';
import type { QueryClient } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { Agent } from '@this/switchboard-api/types.ts';
import { api } from '../api.ts';
import { crewQuery, placesQuery } from '../queries.ts';
import { ConfirmButton } from '../ui/ConfirmButton.tsx';
import { findBranch, toTree } from './crewTree.ts';
import { lossText } from './deletion.ts';

async function consequence(queries: QueryClient, agent: Agent) {
    const [crew, places] = await Promise.all([
        queries.fetchQuery(crewQuery(agent.crew_id)),
        queries.fetchQuery(placesQuery(agent.id, true)),
    ]);
    const tree = toTree(crew);
    const branch = tree && findBranch(tree, agent.id);
    if (branch === undefined) {
        throw new Error('The agent does not exist any more.');
    }
    return (
        <>
            <strong>{lossText(branch, places)}</strong> The conversation, its files and its place in the sandbox are
            gone for good.
        </>
    );
}

export function DeleteAgentButton({ agent }: { agent: Agent }) {
    return (
        <ConfirmButton
            label="Delete"
            icon={<DeleteRegular />}
            question={`Delete the agent “${agent.name}”?`}
            consequence={(queries) => consequence(queries, agent)}
            action={() => answer(api.DELETE('/v1/agents/{id}', { params: { path: { id: agent.id } } }))}
            leaveTo={agent.caller_id ? `/agents/${agent.caller_id}` : '/agents'}
        />
    );
}
