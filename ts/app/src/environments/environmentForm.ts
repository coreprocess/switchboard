import type { Environment, EnvironmentSpec } from '@this/switchboard-api/types.ts';
import { cleanLines } from '../ui/fields.tsx';
import { ALLOW_ALL, completeRules, type ToolRules, withoutIdleRules } from './toolRules.ts';

/** An MCP server while it is edited. The key stays when the name changes. */
export type ServerDraft = { key: string; name: string; url: string; rules: ToolRules };

export type EnvironmentForm = {
    name: string;
    description: string;
    apt: string[];
    npm: string[];
    pip: string[];
    isLimited: boolean;
    /** Kept while the network is unrestricted, so that switching back and forth loses nothing. */
    hosts: string[];
    allowsPackageManagers: boolean;
    allowsMcpServers: boolean;
    /** The switches of the built-in tools. */
    tools: ToolRules;
    servers: ServerDraft[];
};

/** What the fields are called on the page. */
export const ENVIRONMENT_NAMES: Record<keyof EnvironmentForm, string> = {
    name: 'Name',
    description: 'Description',
    apt: 'Packages (apt)',
    npm: 'Packages (npm)',
    pip: 'Packages (pip)',
    isLimited: 'What the sandbox reaches',
    hosts: 'Allowed hosts',
    allowsPackageManagers: 'Hosts of package managers',
    allowsMcpServers: 'Hosts of MCP servers',
    tools: 'Built-in tools',
    servers: 'MCP servers',
};

export const NEW_ENVIRONMENT: EnvironmentForm = {
    name: '',
    description: '',
    apt: [],
    npm: [],
    pip: [],
    isLimited: true,
    hosts: [],
    allowsPackageManagers: true,
    allowsMcpServers: false,
    tools: ALLOW_ALL,
    servers: [],
};

export function newServer(): ServerDraft {
    return { key: crypto.randomUUID(), name: '', url: '', rules: ALLOW_ALL };
}

export function toForm(environment: Environment): EnvironmentForm {
    const { name, description, packages = {}, networking, tools, mcp_servers = [] } = environment;
    const limits = networking.type === 'limited' ? networking : undefined;
    return {
        name,
        description: description ?? '',
        apt: packages.apt ?? [],
        npm: packages.npm ?? [],
        pip: packages.pip ?? [],
        isLimited: limits !== undefined,
        hosts: limits?.allowed_hosts ?? [],
        allowsPackageManagers: limits?.allow_package_managers ?? false,
        allowsMcpServers: limits?.allow_mcp_servers ?? false,
        tools: completeRules(tools),
        // the name is unique in an environment, and the same key each time keeps an unchanged form unchanged
        servers: mcp_servers.map((server) => ({
            key: server.name,
            name: server.name,
            url: server.url,
            rules: completeRules(server.tools),
        })),
    };
}

export function toSpec(form: EnvironmentForm): EnvironmentSpec {
    return {
        name: form.name.trim(),
        description: form.description.trim() || null,
        packages: { apt: cleanLines(form.apt), npm: cleanLines(form.npm), pip: cleanLines(form.pip) },
        networking: form.isLimited
            ? {
                  type: 'limited',
                  allowed_hosts: cleanLines(form.hosts),
                  allow_package_managers: form.allowsPackageManagers,
                  allow_mcp_servers: form.allowsMcpServers,
              }
            : { type: 'unrestricted' },
        tools: withoutIdleRules(form.tools),
        mcp_servers: form.servers.map(({ name, url, rules }) => ({
            name: name.trim(),
            url: url.trim(),
            tools: withoutIdleRules(rules),
        })),
    };
}

/** The server's rule (`is_package`): package names reach a command line. */
const PACKAGE = /^(?!-)[\w\-.@/=<>~+:[\],]{1,200}$/;

export function packageProblem(names: string[]): string | undefined {
    const bad = cleanLines(names).find((name) => !PACKAGE.test(name));
    return bad === undefined ? undefined : `“${bad}” is not the name of a package.`;
}

/** Packages that the network's limits would keep from being installed. */
export function lacksPackageHosts(form: EnvironmentForm): boolean {
    const hasPackages = cleanLines([...form.apt, ...form.npm, ...form.pip]).length > 0;
    return hasPackages && form.isLimited && !form.allowsPackageManagers;
}
