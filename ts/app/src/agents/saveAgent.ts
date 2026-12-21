import { answer } from '@this/switchboard-api/client.ts';
import type { Agent, AgentSpec } from '@this/switchboard-api/types.ts';
import { api } from '../api.ts';

export function createAgent(spaceId: string, spec: AgentSpec): Promise<Agent> {
    return answer(api.POST('/v1/agents', { body: { ...spec, space_id: spaceId } }));
}

/** Saves a new version, if `version` is still the newest one. */
export function updateAgent(id: string, version: number, spec: AgentSpec): Promise<Agent> {
    return answer(api.PUT('/v1/agents/{id}', { params: { path: { id } }, body: { ...spec, version } }));
}
