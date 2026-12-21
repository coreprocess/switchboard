import { useQuery } from '@tanstack/react-query';
import { agentsQuery, agentVersionsQuery, modelsQuery } from '../queries.ts';
import { useSpace } from '../spaces/SpaceContext.ts';
import type { DeploymentForm } from './deploymentForm.ts';

/** Why sessions of the deployment would be refused because of a model the agent uses, or brings in. */
export function useModelProblems({ agent: reference, budget }: DeploymentForm): string[] {
    const models = useQuery(modelsQuery).data;
    const agents = useQuery(agentsQuery(useSpace().id, true)).data ?? [];
    const versions = useQuery({ ...agentVersionsQuery(reference.id), enabled: reference.id !== '' }).data ?? [];
    const agent = reference.version ? versions.find(({ version }) => version === reference.version) : versions[0];
    if (models === undefined || agent === undefined) {
        return [];
    }
    const { advisor, subagents = [] } = agent.multiagent ?? {};
    const used = new Set([
        agent.model.id,
        ...(advisor ? [advisor.id] : []),
        ...subagents.flatMap(({ id }) => agents.find((other) => other.id === id)?.model.id ?? []),
    ]);
    return [...used].flatMap((id) => {
        const model = models.find((candidate) => candidate.id === id);
        if (model === undefined) {
            return [`The model “${id}” is not deployed, so sessions cannot start.`];
        }
        const isRefused = budget.trim() !== '' && !model.price;
        return isRefused
            ? [`The model “${id}” has no known price, so a budget cannot be kept and sessions will be refused.`]
            : [];
    });
}
