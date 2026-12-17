import { expect, test } from 'vitest';
import { ALLOW_ALL, settingOf, type ToolRules, withAll, withDefaults, withoutTool, withSetting } from './toolRules.ts';

const TOOLS = ['bash', 'read', 'write'];

test('a tool follows the defaults until it has a setting of its own', () => {
    const rules = withSetting(ALLOW_ALL, 'bash', { asksFirst: true });
    expect(settingOf(rules, 'bash')).toEqual({ isEnabled: true, asksFirst: true });
    expect(settingOf(rules, 'read')).toEqual({ isEnabled: true, asksFirst: false });
    expect(rules.configs).toEqual([{ name: 'bash', permission_policy: { type: 'always_ask' } }]);
});

test('switching something back leaves no exception', () => {
    const off = withSetting(ALLOW_ALL, 'bash', { isEnabled: false });
    expect(withSetting(off, 'bash', { isEnabled: true }).configs).toEqual([{ name: 'bash' }]);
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

test('a forgotten tool follows the defaults again', () => {
    expect(withoutTool(withSetting(ALLOW_ALL, 'x', { isEnabled: false }), 'x')).toEqual(ALLOW_ALL);
});
