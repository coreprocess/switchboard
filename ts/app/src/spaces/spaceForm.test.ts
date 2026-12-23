import { expect, test } from 'vitest';
import { retentionText, spaceProblem, toForm, toSpec } from './spaceForm.ts';

test('a workspace survives being edited', () => {
    const spec = { name: 'ops', retention_days: 30, mcp_servers: ['https://mcp.example.com/mcp'] };
    expect(toSpec(toForm(spec))).toEqual(spec);
    expect(toForm({ name: 'ops', mcp_servers: [] })).toEqual({ name: 'ops', days: '90', servers: [] });
});

test('says what is wrong with it', () => {
    const form = toForm({ name: 'ops', mcp_servers: [] });
    expect(spaceProblem(form)).toBeUndefined();
    expect(spaceProblem({ ...form, name: ' ' })).toContain('name');
    for (const days of ['', '0', '1.5', '4000', 'many']) {
        expect(spaceProblem({ ...form, days })).toContain('whole number');
    }
    expect([retentionText(1), retentionText()]).toEqual(['1 day', '90 days']);
});
