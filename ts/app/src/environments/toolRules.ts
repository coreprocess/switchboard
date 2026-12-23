// Which tools of one source agents have, and which of them ask a person first: defaults, and exceptions by name.

import type { ToolDefaults, ToolRule, ToolRules as ToolRulesInput } from '@this/switchboard-api/types.ts';

export type ToolRules = { defaults: Required<ToolDefaults>; tools: ToolRule[] };
export type ToolSetting = { isEnabled: boolean; asksFirst: boolean };

export const ALLOW_ALL: ToolRules = { defaults: { enabled: true, permission: 'always_allow' }, tools: [] };

const permission = (asksFirst: boolean) => (asksFirst ? 'always_ask' : 'always_allow');

/** Rules as the server sends them, with what they leave out. */
export function completeRules({ defaults, tools = [] }: ToolRulesInput = {}): ToolRules {
    return { defaults: { ...ALLOW_ALL.defaults, ...defaults }, tools };
}

export function defaultSetting({ defaults }: ToolRules): ToolSetting {
    return { isEnabled: defaults.enabled, asksFirst: defaults.permission === 'always_ask' };
}

/** What holds for one tool. */
export function settingOf(rules: ToolRules, name: string): ToolSetting {
    const rule = rules.tools.find((candidate) => candidate.name === name);
    const defaults = defaultSetting(rules);
    return {
        isEnabled: rule?.enabled ?? defaults.isEnabled,
        asksFirst: rule?.permission ? rule.permission === 'always_ask' : defaults.asksFirst,
    };
}

/** Changes one tool; what equals the defaults is no exception. */
export function withSetting(rules: ToolRules, name: string, change: Partial<ToolSetting>): ToolRules {
    const { isEnabled, asksFirst } = { ...settingOf(rules, name), ...change };
    const defaults = defaultSetting(rules);
    const rule: ToolRule = { name };
    if (isEnabled !== defaults.isEnabled) {
        rule.enabled = isEnabled;
    }
    if (asksFirst !== defaults.asksFirst) {
        rule.permission = permission(asksFirst);
    }
    const isKnown = rules.tools.some((candidate) => candidate.name === name);
    const tools = isKnown
        ? rules.tools.map((candidate) => (candidate.name === name ? rule : candidate))
        : [...rules.tools, rule];
    return { ...rules, tools };
}

/** Changes the defaults; every exception keeps its effect. */
export function withDefaults(rules: ToolRules, change: Partial<ToolSetting>): ToolRules {
    const { isEnabled, asksFirst } = { ...defaultSetting(rules), ...change };
    const changed: ToolRules = { ...rules, defaults: { enabled: isEnabled, permission: permission(asksFirst) } };
    return rules.tools.reduce((next, { name }) => withSetting(next, name, settingOf(rules, name)), changed);
}

/** The same for every tool, without exceptions. */
export function withAll(rules: ToolRules, names: readonly string[], change: Partial<ToolSetting>): ToolRules {
    return names.reduce((next, name) => withSetting(next, name, change), withDefaults(rules, change));
}

/** What a switch for all tools shows. Whether tools ask counts for those that are enabled. */
export function settingOfAll(rules: ToolRules, names: readonly string[]): ToolSetting & { isAnyEnabled: boolean } {
    const settings = names.map((name) => settingOf(rules, name));
    const enabled = settings.filter(({ isEnabled }) => isEnabled);
    const isAnyEnabled = enabled.length > 0;
    return {
        isAnyEnabled,
        isEnabled: enabled.length === settings.length,
        asksFirst: (isAnyEnabled ? enabled : settings).every(({ asksFirst }) => asksFirst),
    };
}

export function withoutTool(rules: ToolRules, name: string): ToolRules {
    return { ...rules, tools: rules.tools.filter((rule) => rule.name !== name) };
}

/** The rules without entries that change nothing: they are left over from switching something back. */
export function withoutIdleRules(rules: ToolRules): ToolRules {
    return { ...rules, tools: rules.tools.filter(({ enabled, permission: own }) => enabled != null || own != null) };
}
