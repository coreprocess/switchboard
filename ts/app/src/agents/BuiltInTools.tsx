import { SwitchField } from '../ui/fields.tsx';
import { Section } from '../ui/Section.tsx';
import { BUILT_IN_TOOLS, newKey, type ToolDraft } from './agentForm.ts';
import { ToolRulesTable } from './ToolRulesTable.tsx';
import { ALLOW_ALL, settingOf, type ToolRules, withAll, withSetting } from './toolRules.ts';

const HINTS: Record<(typeof BUILT_IN_TOOLS)[number], string> = {
    bash: 'runs commands',
    read: 'reads files',
    write: 'creates and replaces files',
    edit: 'changes parts of files',
    glob: 'finds files by name',
    grep: 'searches in files',
    web_fetch: 'loads a web address',
    share_file: 'offers a file for download',
    mcp_download: 'fetches a file from an MCP server; only with the tools of one',
    mcp_upload: 'sends a file to an MCP server; only with the tools of one',
};

function rowsOf(rules: ToolRules, onChange: (rules: ToolRules) => void) {
    const settings = BUILT_IN_TOOLS.map((name) => settingOf(rules, name));
    return [
        {
            name: 'All tools',
            setting: {
                isEnabled: settings.every(({ isEnabled }) => isEnabled),
                asksFirst: settings.every(({ asksFirst }) => asksFirst),
            },
            onChange: (change: Parameters<typeof withAll>[2]) => onChange(withAll(rules, BUILT_IN_TOOLS, change)),
        },
        ...BUILT_IN_TOOLS.map((name) => ({
            name,
            hint: HINTS[name],
            setting: settingOf(rules, name),
            onChange: (change: Parameters<typeof withSetting>[2]) => onChange(withSetting(rules, name, change)),
        })),
    ];
}

type Props = { tools: ToolDraft[]; onChange: (tools: ToolDraft[]) => void };

export function BuiltInTools({ tools, onChange }: Props) {
    const toolset = tools.find((tool) => tool.kind === 'built_in');
    const switchOn = (isOn: boolean) =>
        onChange(
            isOn
                ? [...tools, { kind: 'built_in', key: newKey(), rules: ALLOW_ALL }]
                : tools.filter((tool) => tool.kind !== 'built_in')
        );
    return (
        <Section
            title="Built-in tools"
            about="They work inside the session’s sandbox. A tool that asks first waits until a person allows the call."
        >
            <SwitchField
                label="The agent works with files and commands in a sandbox"
                value={toolset !== undefined}
                onChange={switchOn}
            />
            {toolset !== undefined && (
                <ToolRulesTable
                    label="Built-in tools"
                    rows={rowsOf(toolset.rules, (rules) =>
                        onChange(tools.map((tool) => (tool === toolset ? { ...toolset, rules } : tool)))
                    )}
                />
            )}
        </Section>
    );
}
