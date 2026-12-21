import type { Deployment } from '@this/switchboard-api/types.ts';
import { expect, test } from 'vitest';
import { NEW_DEPLOYMENT, toForm, toSpec } from './deploymentForm.ts';

test('a deployment survives the way through the form', () => {
    const spec = {
        name: 'ops',
        description: null,
        agent: { id: 'agent_1', version: 2 },
        environment_id: 'env_1',
        vault_ids: ['vlt_1'],
        resources: [
            {
                type: 'memory_store' as const,
                memory_store_id: 'memstore_1',
                access: 'read_only' as const,
                instructions: 'x',
            },
            { type: 'file' as const, file_id: 'file_1', mount_path: 'data.csv' },
        ],
        initial_message: [
            { type: 'image' as const, source: { type: 'file' as const, file_id: 'file_2' } },
            { type: 'text' as const, text: 'Look at this.\n' },
        ],
        budget: { max_list_cost_usd: 2.5 },
        for_local_agents: true,
        metadata: { team: 'ops' },
    };
    const deployment: Deployment = { ...spec, id: 'depl_1', space_id: 'space_1', created_at: '', updated_at: '' };
    expect(toSpec(toForm(deployment))).toEqual(spec);
});

test('without a budget there is none', () => {
    expect(toSpec(NEW_DEPLOYMENT)).toMatchObject({ budget: null, initial_message: [] });
});

test('local agents talk to a deployment only when someone said so', () => {
    expect(toSpec(NEW_DEPLOYMENT).for_local_agents).toBe(false);
    const older: Deployment = {
        name: 'ops',
        agent: { id: 'agent_1' },
        environment_id: 'env_1',
        id: 'depl_1',
        space_id: 'space_1',
        created_at: '',
        updated_at: '',
    };
    expect(toForm(older).forLocalAgents).toBe(false);
});
