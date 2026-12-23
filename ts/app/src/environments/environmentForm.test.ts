import type { Environment } from '@this/switchboard-api/types.ts';
import { expect, test } from 'vitest';
import { hostProblem, isHostPattern } from '../ui/hosts.ts';
import { lacksPackageHosts, NEW_ENVIRONMENT, packageProblem, toForm, toSpec } from './environmentForm.ts';

test('an environment survives the way through the form', () => {
    const spec = {
        name: 'python',
        description: 'For reports',
        packages: { apt: ['jq'], npm: [], pip: ['duckdb==1.4.0'] },
        networking: {
            type: 'limited' as const,
            allowed_hosts: ['*.example.com'],
            allow_package_managers: true,
            allow_mcp_servers: false,
        },
        tools: {
            defaults: { enabled: true, permission: 'always_allow' as const },
            tools: [{ name: 'bash', permission: 'always_ask' as const }],
        },
        mcp_servers: [
            {
                name: 'logs',
                url: 'https://logs.example.com/mcp',
                tools: {
                    defaults: { enabled: false, permission: 'always_allow' as const },
                    tools: [{ name: 'query', enabled: true }],
                },
            },
        ],
    };
    const environment: Environment = { ...spec, id: 'env_1', space_id: 'space_1', created_at: '', updated_at: '' };
    expect(toSpec(toForm(environment))).toEqual(spec);
    const open = { ...spec, networking: { type: 'unrestricted' as const } };
    expect(toSpec(toForm({ ...environment, ...open }))).toEqual(open);
});

test('host names follow the rule of the server', () => {
    for (const good of ['api.example.com', '*.example.com']) {
        expect(isHostPattern(good), good).toBe(true);
    }
    for (const bad of ['*', 'https://example.com', 'example.com/path', '*.*.com', 'localhost', 'a..b', '-a.com']) {
        expect(isHostPattern(bad), bad).toBe(false);
    }
    expect(hostProblem(['example.com', ' ', ''])).toBeUndefined();
    expect(hostProblem(['example.com', 'nope'])).toContain('nope');
});

test('package names cannot carry commands', () => {
    expect(packageProblem(['duckdb==1.4.0', '@scope/name', ''])).toBeUndefined();
    for (const bad of ['a; rm -rf /', '$(id)', '--index-url=https://example.com', 'a b']) {
        expect(packageProblem([bad]), bad).toContain('not the name');
    }
});

test('packages need the hosts of package managers', () => {
    const form = { ...NEW_ENVIRONMENT, pip: ['duckdb'], allowsPackageManagers: false };
    expect(lacksPackageHosts(form)).toBe(true);
    expect(lacksPackageHosts({ ...form, isLimited: false })).toBe(false);
    expect(lacksPackageHosts({ ...form, pip: [''] })).toBe(false);
});
