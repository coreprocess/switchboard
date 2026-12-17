import type { Environment, EnvironmentSpec } from '@this/switchboard-api/types.ts';
import { cleanLines } from '../ui/fields.tsx';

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
    metadata: [string, string][];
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
    metadata: 'Metadata',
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
    metadata: [],
};

export function toForm({ name, description, config, metadata = {} }: Environment): EnvironmentForm {
    const { packages = {}, networking } = config;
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
        metadata: Object.entries(metadata),
    };
}

export function toSpec(form: EnvironmentForm): EnvironmentSpec {
    return {
        name: form.name.trim(),
        description: form.description.trim() || null,
        config: {
            packages: { apt: cleanLines(form.apt), npm: cleanLines(form.npm), pip: cleanLines(form.pip) },
            networking: form.isLimited
                ? {
                      type: 'limited',
                      allowed_hosts: cleanLines(form.hosts),
                      allow_package_managers: form.allowsPackageManagers,
                      allow_mcp_servers: form.allowsMcpServers,
                  }
                : { type: 'unrestricted' },
        },
        metadata: Object.fromEntries(form.metadata.filter(([name]) => name.trim() !== '')),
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
