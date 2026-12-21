import type { AgentRef, ContentBlock, Deployment, DeploymentSpec, Resource } from '@this/switchboard-api/types.ts';
import { textOf } from '../sessions/conversation.ts';

export type DeploymentForm = {
    name: string;
    description: string;
    agent: AgentRef;
    environmentId: string;
    vaultIds: string[];
    resources: Resource[];
    opening: string;
    /** Pictures and documents of the first message. */
    openingFiles: ContentBlock[];
    /** In dollars, as it is typed. */
    budget: string;
    /** Whether people's local agents may talk to it over the MCP server. */
    forLocalAgents: boolean;
    metadata: [string, string][];
};

/** What the fields are called on the page. */
export const DEPLOYMENT_NAMES: Record<keyof DeploymentForm, string> = {
    name: 'Name',
    description: 'Description',
    agent: 'Agent',
    environmentId: 'Environment',
    vaultIds: 'Vaults',
    resources: 'Memory and files',
    opening: 'First message',
    openingFiles: 'Files of the first message',
    budget: 'Budget per session',
    forLocalAgents: 'Local agents',
    metadata: 'Metadata',
};

export const NEW_DEPLOYMENT: DeploymentForm = {
    name: '',
    description: '',
    agent: { id: '' },
    environmentId: '',
    vaultIds: [],
    resources: [],
    opening: '',
    openingFiles: [],
    budget: '',
    forLocalAgents: false,
    metadata: [],
};

export function toForm(deployment: Deployment): DeploymentForm {
    const { initial_message = [], budget, metadata = {} } = deployment;
    return {
        name: deployment.name,
        description: deployment.description ?? '',
        agent: deployment.agent,
        environmentId: deployment.environment_id,
        vaultIds: deployment.vault_ids ?? [],
        resources: deployment.resources ?? [],
        opening: textOf(initial_message),
        openingFiles: initial_message.filter((block) => block.type !== 'text'),
        budget: budget ? String(budget.max_list_cost_usd) : '',
        forLocalAgents: deployment.for_local_agents ?? false,
        metadata: Object.entries(metadata),
    };
}

export function toSpec(form: DeploymentForm): DeploymentSpec {
    const opening: ContentBlock[] = form.opening.trim() === '' ? [] : [{ type: 'text', text: form.opening }];
    return {
        name: form.name.trim(),
        description: form.description.trim() || null,
        agent: form.agent,
        environment_id: form.environmentId,
        vault_ids: form.vaultIds,
        resources: form.resources,
        initial_message: [...form.openingFiles, ...opening],
        budget: form.budget.trim() === '' ? null : { max_list_cost_usd: Number(form.budget) },
        for_local_agents: form.forLocalAgents,
        metadata: Object.fromEntries(form.metadata.filter(([name]) => name.trim() !== '')),
    };
}
