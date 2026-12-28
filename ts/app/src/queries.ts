// What the pages read from the server. Every change of something invalidates all of it (see App.tsx): the lists are
// small, and nothing on the screen can be out of date that way. Lists show the things of one workspace.

import { infiniteQueryOptions, queryOptions } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { CrewFilter } from '@this/switchboard-api/types.ts';
import { api } from './api.ts';

/** Agents change without anyone here doing something. */
const AGENTS_INTERVAL_MS = 15_000;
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

/** What is stored for the MCP servers of a workspace that bring a configuration page. */
export const mcpConfigurationsQuery = (spaceId: string) =>
    queryOptions({
        queryKey: ['space', spaceId, 'mcp_configurations'],
        queryFn: async () =>
            (await answer(api.GET('/v1/spaces/{id}/mcp_configurations', { params: path(spaceId) }))).data,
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

export const professionsQuery = (space_id: string) =>
    queryOptions({
        queryKey: ['professions', { space_id }],
        queryFn: async () => (await answer(api.GET('/v1/professions', { params: { query: { space_id } } }))).data,
    });

export const professionQuery = (id: string) =>
    queryOptions({
        queryKey: ['profession', id],
        queryFn: () => answer(api.GET('/v1/professions/{id}', { params: path(id) })),
    });

export const professionVersionsQuery = (id: string) =>
    queryOptions({
        queryKey: ['profession', id, 'versions'],
        queryFn: async () => (await answer(api.GET('/v1/professions/{id}/versions', { params: path(id) }))).data,
    });

/** What agents can depend on, as the API's addresses name it. */
export type AffectedKind = 'professions' | 'environments' | 'skills' | 'memory-stores';

/** Who works with something. It is asked for again each time: agents start and end all the while. */
export const affectedQuery = (kind: AffectedKind, id: string) =>
    queryOptions({
        queryKey: ['affected', kind, id],
        queryFn: () => answer(api.GET(`/v1/${kind}/{id}/affected`, { params: path(id) })),
        gcTime: 0,
    });

export const environmentsQuery = (space_id: string) =>
    queryOptions({
        queryKey: ['environments', { space_id }],
        queryFn: async () => (await answer(api.GET('/v1/environments', { params: { query: { space_id } } }))).data,
    });

export const environmentQuery = (id: string) =>
    queryOptions({
        queryKey: ['environment', id],
        queryFn: () => answer(api.GET('/v1/environments/{id}', { params: path(id) })),
    });

export const credentialsQuery = (environmentId: string) =>
    queryOptions({
        queryKey: ['environment', environmentId, 'credentials'],
        queryFn: async () =>
            (await answer(api.GET('/v1/environments/{id}/credentials', { params: path(environmentId) }))).data,
    });

export const memoryStoresQuery = (space_id: string) =>
    queryOptions({
        queryKey: ['memory_stores', { space_id }],
        queryFn: async () => (await answer(api.GET('/v1/memory-stores', { params: { query: { space_id } } }))).data,
    });

export const memoryStoreQuery = (id: string) =>
    queryOptions({
        queryKey: ['memory_store', id],
        queryFn: () => answer(api.GET('/v1/memory-stores/{id}', { params: path(id) })),
    });

export const memoriesQuery = (storeId: string) =>
    queryOptions({
        queryKey: ['memory_store', storeId, 'memories'],
        queryFn: async () => (await answer(api.GET('/v1/memory-stores/{id}/memories', { params: path(storeId) }))).data,
    });

const memoryParams = (storeId: string, file: string) => ({ ...path(storeId), query: { path: file } });

export const memoryQuery = (storeId: string, file: string) =>
    queryOptions({
        queryKey: ['memory_store', storeId, 'memory', file],
        queryFn: () => answer(api.GET('/v1/memory-stores/{id}/memory', { params: memoryParams(storeId, file) })),
    });

export const memoryVersionsQuery = (storeId: string, file: string) =>
    infiniteQueryOptions({
        queryKey: ['memory_store', storeId, 'memory_versions', file],
        queryFn: ({ pageParam }) => {
            const params = { ...path(storeId), query: { path: file, before: pageParam || undefined } };
            return answer(api.GET('/v1/memory-stores/{id}/memory_versions', { params }));
        },
        initialPageParam: '',
        getNextPageParam: (last) => last.next ?? undefined,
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

export const crewsQuery = (filter: CrewFilter) =>
    infiniteQueryOptions({
        queryKey: ['crews', filter],
        queryFn: ({ pageParam }) =>
            answer(api.GET('/v1/crews', { params: { query: { ...filter, before: pageParam || undefined } } })),
        initialPageParam: '',
        getNextPageParam: (last) => last.next ?? undefined,
        refetchInterval: AGENTS_INTERVAL_MS,
    });

export const crewQuery = (id: string) =>
    queryOptions({
        queryKey: ['crew', id],
        queryFn: () => answer(api.GET('/v1/crews/{id}', { params: path(id) })),
        refetchInterval: AGENTS_INTERVAL_MS,
    });

export const agentQuery = (id: string) =>
    queryOptions({
        queryKey: ['agent', id],
        queryFn: () => answer(api.GET('/v1/agents/{id}', { params: path(id) })),
    });

/** What the agent works with, what it would have without its deviations, and these. */
export const agentSetupQuery = (id: string) =>
    queryOptions({
        queryKey: ['agent', id, 'setup'],
        queryFn: () => answer(api.GET('/v1/agents/{id}/setup', { params: path(id) })),
    });

export const loopsQuery = (agentId: string) =>
    queryOptions({
        queryKey: ['agent', agentId, 'loops'],
        queryFn: async () => (await answer(api.GET('/v1/agents/{id}/loops', { params: path(agentId) }))).data,
    });

/** Where the agent takes part, alone or with everyone below it: their channels, and threads they are registered for. */
export const placesQuery = (agentId: string, with_below = false) =>
    queryOptions({
        queryKey: ['agent', agentId, 'places', { with_below }],
        queryFn: () =>
            answer(api.GET('/v1/agents/{id}/places', { params: { ...path(agentId), query: { with_below } } })),
    });

export const channelsQuery = queryOptions({
    queryKey: ['channels'],
    queryFn: async () => (await answer(api.GET('/v1/channels'))).data,
});
