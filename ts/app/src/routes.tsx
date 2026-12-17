import { Spinner } from '@fluentui/react-components';
import type { ComponentType } from 'react';
import { Navigate, type RouteObject } from 'react-router';
import { RouteError } from './shell/RouteError.tsx';
import { Shell } from './shell/Shell.tsx';

/** A page whose code is loaded when someone opens it. */
function page(path: string, load: () => Promise<ComponentType>): RouteObject {
    return { path, lazy: async () => ({ Component: await load() }) };
}

export const routes: RouteObject[] = [
    {
        element: <Shell />,
        errorElement: <RouteError />,
        hydrateFallbackElement: <Spinner />,
        children: [
            {
                errorElement: <RouteError />,
                children: [
                    { index: true, element: <Navigate to="/sessions" replace /> },
                    page('sessions', async () => (await import('./sessions/SessionsPage.tsx')).SessionsPage),
                    page('sessions/:id', async () => (await import('./sessions/SessionPage.tsx')).SessionPage),
                    page('agents', async () => (await import('./agents/AgentsPage.tsx')).AgentsPage),
                    page('agents/new', async () => (await import('./agents/NewAgentPage.tsx')).NewAgentPage),
                    page('agents/:id', async () => (await import('./agents/AgentPage.tsx')).AgentPage),
                    page(
                        'agents/:id/versions',
                        async () => (await import('./agents/AgentVersionsPage.tsx')).AgentVersionsPage
                    ),
                    page(
                        'deployments',
                        async () => (await import('./deployments/DeploymentsPage.tsx')).DeploymentsPage
                    ),
                    page(
                        'deployments/new',
                        async () => (await import('./deployments/DeploymentPage.tsx')).NewDeploymentPage
                    ),
                    page(
                        'deployments/:id',
                        async () => (await import('./deployments/DeploymentPage.tsx')).DeploymentPage
                    ),
                    page(
                        'environments',
                        async () => (await import('./environments/EnvironmentsPage.tsx')).EnvironmentsPage
                    ),
                    page(
                        'environments/new',
                        async () => (await import('./environments/EnvironmentPage.tsx')).NewEnvironmentPage
                    ),
                    page(
                        'environments/:id',
                        async () => (await import('./environments/EnvironmentPage.tsx')).EnvironmentPage
                    ),
                    page('vaults', async () => (await import('./vaults/VaultsPage.tsx')).VaultsPage),
                    page('vaults/:id', async () => (await import('./vaults/VaultPage.tsx')).VaultPage),
                    page('memory', async () => (await import('./memory/MemoryStoresPage.tsx')).MemoryStoresPage),
                    page('memory/:id', async () => (await import('./memory/MemoryStorePage.tsx')).MemoryStorePage),
                    page('skills', async () => (await import('./skills/SkillsPage.tsx')).SkillsPage),
                    page('skills/:id', async () => (await import('./skills/SkillPage.tsx')).SkillPage),
                    page('models', async () => (await import('./models/ModelsPage.tsx')).ModelsPage),
                ],
            },
        ],
    },
];
