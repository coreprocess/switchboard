// What the pages read from the server. Every change of something invalidates all of it (see App.tsx): the lists are
// small, and nothing on the screen can be out of date that way. Lists show the things of one workspace.

import { infiniteQueryOptions, queryOptions } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { SessionStatus } from '@this/switchboard-api/types.ts';
import { api } from './api.ts';

/** Sessions change without anyone here doing something. */
const SESSIONS_INTERVAL_MS = 15_000;
/** The server itself keeps its list of models for five minutes. */
const MODELS_STALE_MS = 60_000;

const path = (id: string) => ({ path: { id } });

/** The workspaces of the person, each with what they may do in it. */
export const spacesQuery = queryOptions({
    queryKey: ['spaces'],
    queryFn: async () => (await answer(api.GET('/v1/spaces'))).data,
});

export const membersQuery = (spaceId: string) =>
    queryOptions({
        queryKey: ['space', spaceId, 'members'],
        queryFn: async () => (await answer(api.GET('/v1/spaces/{id}/members', { params: path(spaceId) }))).data,
    });

export const peopleQuery = queryOptions({
    queryKey: ['people'],
    queryFn: async () => (await answer(api.GET('/v1/people'))).data,
});

export const modelsQuery = queryOptions({
    queryKey: ['models'],
    queryFn: async () => (await answer(api.GET('/v1/models'))).data,
    staleTime: MODELS_STALE_MS,
});

export const agentsQuery = (space_id: string, include_archived = false) =>
    queryOptions({
        queryKey: ['agents', { space_id, include_archived }],
        queryFn: async () =>
            (await answer(api.GET('/v1/agents', { params: { query: { space_id, include_archived } } }))).data,
    });

export const agentQuery = (id: string) =>
    queryOptions({
        queryKey: ['agent', id],
        queryFn: () => answer(api.GET('/v1/agents/{id}', { params: path(id) })),
    });

export const agentVersionsQuery = (id: string) =>
    queryOptions({
        queryKey: ['agent', id, 'versions'],
        queryFn: async () => (await answer(api.GET('/v1/agents/{id}/versions', { params: path(id) }))).data,
    });

export const deploymentsQuery = (space_id: string, include_archived = false) =>
    queryOptions({
        queryKey: ['deployments', { space_id, include_archived }],
        queryFn: async () =>
            (await answer(api.GET('/v1/deployments', { params: { query: { space_id, include_archived } } }))).data,
    });

export const deploymentQuery = (id: string) =>
    queryOptions({
        queryKey: ['deployment', id],
        queryFn: () => answer(api.GET('/v1/deployments/{id}', { params: path(id) })),
    });

export const environmentsQuery = (space_id: string, include_archived = false) =>
    queryOptions({
        queryKey: ['environments', { space_id, include_archived }],
        queryFn: async () =>
            (await answer(api.GET('/v1/environments', { params: { query: { space_id, include_archived } } }))).data,
    });

export const environmentQuery = (id: string) =>
    queryOptions({
        queryKey: ['environment', id],
        queryFn: () => answer(api.GET('/v1/environments/{id}', { params: path(id) })),
    });

export const vaultsQuery = (space_id: string, include_archived = false) =>
    queryOptions({
        queryKey: ['vaults', { space_id, include_archived }],
        queryFn: async () =>
            (await answer(api.GET('/v1/vaults', { params: { query: { space_id, include_archived } } }))).data,
    });

export const vaultQuery = (id: string) =>
    queryOptions({
        queryKey: ['vault', id],
        queryFn: () => answer(api.GET('/v1/vaults/{id}', { params: path(id) })),
    });

export const credentialsQuery = (vaultId: string) =>
    queryOptions({
        queryKey: ['vault', vaultId, 'credentials'],
        queryFn: async () => (await answer(api.GET('/v1/vaults/{id}/credentials', { params: path(vaultId) }))).data,
    });

export const memoryStoresQuery = (space_id: string, include_archived = false) =>
    queryOptions({
        queryKey: ['memory_stores', { space_id, include_archived }],
        queryFn: async () =>
            (await answer(api.GET('/v1/memory_stores', { params: { query: { space_id, include_archived } } }))).data,
    });

export const memoryStoreQuery = (id: string) =>
    queryOptions({
        queryKey: ['memory_store', id],
        queryFn: () => answer(api.GET('/v1/memory_stores/{id}', { params: path(id) })),
    });

export const memoriesQuery = (storeId: string) =>
    queryOptions({
        queryKey: ['memory_store', storeId, 'memories'],
        queryFn: async () => (await answer(api.GET('/v1/memory_stores/{id}/memories', { params: path(storeId) }))).data,
    });

const memoryParams = (storeId: string, file: string) => ({ ...path(storeId), query: { path: file } });

export const memoryQuery = (storeId: string, file: string) =>
    queryOptions({
        queryKey: ['memory_store', storeId, 'memory', file],
        queryFn: () => answer(api.GET('/v1/memory_stores/{id}/memory', { params: memoryParams(storeId, file) })),
    });

export const memoryVersionsQuery = (storeId: string, file: string) =>
    queryOptions({
        queryKey: ['memory_store', storeId, 'memory_versions', file],
        queryFn: async () =>
            (await answer(api.GET('/v1/memory_stores/{id}/memory_versions', { params: memoryParams(storeId, file) })))
                .data,
    });

export const skillsQuery = (space_id: string) =>
    queryOptions({
        queryKey: ['skills', { space_id }],
        queryFn: async () => (await answer(api.GET('/v1/skills', { params: { query: { space_id } } }))).data,
    });

export const skillQuery = (id: string) =>
    queryOptions({
        queryKey: ['skill', id],
        queryFn: () => answer(api.GET('/v1/skills/{id}', { params: path(id) })),
    });

export const skillFilesQuery = (id: string, version: number) =>
    queryOptions({
        queryKey: ['skill', id, 'version', version],
        queryFn: async () =>
            (await answer(api.GET('/v1/skills/{id}/versions/{version}', { params: { path: { id, version } } }))).files,
        // a version never changes
        staleTime: 'static',
    });

export type SessionFilter = {
    space_id: string;
    status?: SessionStatus;
    agent_id?: string;
    deployment_id?: string;
    include_archived?: boolean;
};

export const sessionsQuery = (filter: SessionFilter) =>
    infiniteQueryOptions({
        queryKey: ['sessions', filter],
        queryFn: ({ pageParam }) =>
            answer(api.GET('/v1/sessions', { params: { query: { ...filter, page: pageParam } } })),
        initialPageParam: undefined as string | undefined,
        getNextPageParam: (last) => last.next_page ?? undefined,
        refetchInterval: SESSIONS_INTERVAL_MS,
    });

export const sessionQuery = (id: string) =>
    queryOptions({
        queryKey: ['session', id],
        queryFn: () => answer(api.GET('/v1/sessions/{id}', { params: path(id) })),
    });
