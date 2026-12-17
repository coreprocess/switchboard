// Which tools of a toolset an agent has, and which of them ask a person first: defaults, and exceptions by name.

import type { ToolConfig, ToolDefaults } from '@this/switchboard-api/types.ts';

export type ToolRules = { defaults: Required<ToolDefaults>; configs: ToolConfig[] };
export type ToolSetting = { isEnabled: boolean; asksFirst: boolean };

export const ALLOW_ALL: ToolRules = {
    defaults: { enabled: true, permission_policy: { type: 'always_allow' } },
    configs: [],
};

const policy = (asksFirst: boolean) => ({ type: asksFirst ? 'always_ask' : 'always_allow' }) as const;

export function defaultSetting({ defaults }: ToolRules): ToolSetting {
    return { isEnabled: defaults.enabled, asksFirst: defaults.permission_policy.type === 'always_ask' };
}

/** What holds for one tool. */
export function settingOf(rules: ToolRules, name: string): ToolSetting {
    const config = rules.configs.find((candidate) => candidate.name === name);
    const defaults = defaultSetting(rules);
    return {
        isEnabled: config?.enabled ?? defaults.isEnabled,
        asksFirst: config?.permission_policy ? config.permission_policy.type === 'always_ask' : defaults.asksFirst,
    };
}

/** Changes one tool; what equals the defaults is no exception. */
export function withSetting(rules: ToolRules, name: string, change: Partial<ToolSetting>): ToolRules {
    const { isEnabled, asksFirst } = { ...settingOf(rules, name), ...change };
    const defaults = defaultSetting(rules);
    const config: ToolConfig = { name };
    if (isEnabled !== defaults.isEnabled) {
        config.enabled = isEnabled;
    }
    if (asksFirst !== defaults.asksFirst) {
        config.permission_policy = policy(asksFirst);
    }
    const isKnown = rules.configs.some((candidate) => candidate.name === name);
    const configs = isKnown
        ? rules.configs.map((candidate) => (candidate.name === name ? config : candidate))
        : [...rules.configs, config];
    return { ...rules, configs };
}

/** Changes the defaults; every exception keeps its effect. */
export function withDefaults(rules: ToolRules, change: Partial<ToolSetting>): ToolRules {
    const { isEnabled, asksFirst } = { ...defaultSetting(rules), ...change };
    const changed = { ...rules, defaults: { enabled: isEnabled, permission_policy: policy(asksFirst) } };
    return rules.configs.reduce((next, { name }) => withSetting(next, name, settingOf(rules, name)), changed);
}

/** The same for every tool, without exceptions. */
export function withAll(rules: ToolRules, names: readonly string[], change: Partial<ToolSetting>): ToolRules {
    return names.reduce((next, name) => withSetting(next, name, change), withDefaults(rules, change));
}

export function withoutTool(rules: ToolRules, name: string): ToolRules {
    return { ...rules, configs: rules.configs.filter((config) => config.name !== name) };
}
