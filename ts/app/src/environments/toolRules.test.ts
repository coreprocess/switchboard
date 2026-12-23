import { expect, test } from 'vitest';
import {
    ALLOW_ALL,
    completeRules,
    settingOf,
    settingOfAll,
    type ToolRules,
    withAll,
    withDefaults,
    withoutIdleRules,
    withoutTool,
    withSetting,
} from './toolRules.ts';

const TOOLS = ['bash', 'read', 'write'];

test('a tool follows the defaults until it has a setting of its own', () => {
    const rules = withSetting(ALLOW_ALL, 'bash', { asksFirst: true });
    expect(settingOf(rules, 'bash')).toEqual({ isEnabled: true, asksFirst: true });
    expect(settingOf(rules, 'read')).toEqual({ isEnabled: true, asksFirst: false });
    expect(rules.tools).toEqual([{ name: 'bash', permission: 'always_ask' }]);
});

test('switching something back leaves no exception', () => {
    const off = withSetting(ALLOW_ALL, 'bash', { isEnabled: false });
    expect(withSetting(off, 'bash', { isEnabled: true }).tools).toEqual([{ name: 'bash' }]);
});

test('exceptions keep their effect when the defaults change', () => {
    const only: ToolRules = withSetting(withDefaults(ALLOW_ALL, { isEnabled: false }), 'query', { isEnabled: true });
    expect(settingOf(only, 'query').isEnabled).toBe(true);
    expect(settingOf(withDefaults(only, { isEnabled: true }), 'query').isEnabled).toBe(true);
    expect(settingOf(withDefaults(only, { asksFirst: true }), 'query')).toEqual({ isEnabled: true, asksFirst: false });
});

test('all tools at once', () => {
    const mixed = withSetting(ALLOW_ALL, 'bash', { isEnabled: false, asksFirst: true });
    const none = withAll(mixed, TOOLS, { isEnabled: false });
    expect(TOOLS.map((name) => settingOf(none, name).isEnabled)).toEqual([false, false, false]);
    expect(settingOf(none, 'bash').asksFirst).toBe(true);
});

test('a switch for all tools counts those that are enabled', () => {
    expect(settingOfAll(ALLOW_ALL, TOOLS)).toEqual({ isAnyEnabled: true, isEnabled: true, asksFirst: false });
    const some = withSetting(withAll(ALLOW_ALL, TOOLS, { asksFirst: true }), 'bash', {
        isEnabled: false,
        asksFirst: false,
    });
    expect(settingOfAll(some, TOOLS)).toEqual({ isAnyEnabled: true, isEnabled: false, asksFirst: true });
    const none = withAll(ALLOW_ALL, TOOLS, { isEnabled: false });
    expect(settingOfAll(none, TOOLS)).toEqual({ isAnyEnabled: false, isEnabled: false, asksFirst: false });
});

test('a forgotten tool follows the defaults again', () => {
    expect(withoutTool(withSetting(ALLOW_ALL, 'x', { isEnabled: false }), 'x')).toEqual(ALLOW_ALL);
});

test('entries that change nothing are not saved', () => {
    const back = withSetting(withSetting(ALLOW_ALL, 'bash', { isEnabled: false }), 'bash', { isEnabled: true });
    expect(withoutIdleRules(back)).toEqual(ALLOW_ALL);
});

test('what the server leaves out has its default', () => {
    expect(completeRules()).toEqual(ALLOW_ALL);
    expect(completeRules({ defaults: { enabled: false } }).defaults).toEqual({
        enabled: false,
        permission: 'always_allow',
    });
});
