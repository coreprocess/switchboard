import { Spinner } from '@fluentui/react-components';
import type { ComponentType } from 'react';
import { Navigate, type RouteObject } from 'react-router';
import { NotFoundPage } from './shell/NotFoundPage.tsx';
import { RouteError } from './shell/RouteError.tsx';
import { Shell } from './shell/Shell.tsx';
import { InSpace } from './spaces/SpaceProvider.tsx';

/** A page whose code is loaded when someone opens it. */
function page(path: string, load: () => Promise<ComponentType>): RouteObject {
    return { path, lazy: async () => ({ Component: await load() }) };
}

/** What a workspace holds; each page shows the things of the one that is chosen. */
const spacePages: RouteObject[] = [
    { index: true, element: <Navigate to="/agents" replace /> },
    page('agents', async () => (await import('./agents/AgentsPage.tsx')).AgentsPage),
    page('agents/new', async () => (await import('./agents/StartAgentPage.tsx')).StartAgentPage),
    page('agents/:id', async () => (await import('./agents/AgentPage.tsx')).AgentPage),
    page('agents/:id/setup', async () => (await import('./agents/AgentSetupPage.tsx')).AgentSetupPage),
    page('professions', async () => (await import('./professions/ProfessionsPage.tsx')).ProfessionsPage),
    page('professions/new', async () => (await import('./professions/ProfessionPage.tsx')).NewProfessionPage),
    page('professions/:id', async () => (await import('./professions/ProfessionPage.tsx')).ProfessionPage),
    page(
        'professions/:id/versions',
        async () => (await import('./professions/ProfessionVersionsPage.tsx')).ProfessionVersionsPage
    ),
    page('environments', async () => (await import('./environments/EnvironmentsPage.tsx')).EnvironmentsPage),
    page('environments/new', async () => (await import('./environments/EnvironmentPage.tsx')).NewEnvironmentPage),
    page('environments/:id', async () => (await import('./environments/EnvironmentPage.tsx')).EnvironmentPage),
    page('memory', async () => (await import('./memory/MemoryStoresPage.tsx')).MemoryStoresPage),
    page('memory/:id', async () => (await import('./memory/MemoryStorePage.tsx')).MemoryStorePage),
    page('skills', async () => (await import('./skills/SkillsPage.tsx')).SkillsPage),
    page('skills/:id', async () => (await import('./skills/SkillPage.tsx')).SkillPage),
];

export const routes: RouteObject[] = [
    {
        element: <Shell />,
        errorElement: <RouteError />,
        hydrateFallbackElement: <Spinner />,
        children: [
            {
                errorElement: <RouteError />,
                children: [
                    page('channels', async () => (await import('./channels/ChannelsPage.tsx')).ChannelsPage),
                    page('files/:token/:name', async () => (await import('./files/PostedFilePage.tsx')).PostedFilePage),
                    page(
                        'oauth/callback',
                        async () => (await import('./credentials/SignInReturnPage.tsx')).SignInReturnPage
                    ),
                    page('models', async () => (await import('./models/ModelsPage.tsx')).ModelsPage),
                    page('workspaces', async () => (await import('./spaces/SpacesPage.tsx')).SpacesPage),
                    page('workspaces/:id', async () => (await import('./spaces/SpacePage.tsx')).SpacePage),
                    { element: <InSpace />, children: spacePages },
                    { path: '*', element: <NotFoundPage /> },
                ],
            },
        ],
    },
];
