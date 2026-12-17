import { Button, Input, makeStyles } from '@fluentui/react-components';
import { AddRegular } from '@fluentui/react-icons';
import { useState } from 'react';
import { useIsEditing } from '../ui/Editing.ts';
import { SwitchField, TextField } from '../ui/fields.tsx';
import { ItemCard } from '../ui/ItemCard.tsx';
import { Section } from '../ui/Section.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { type AgentForm, newKey, type ServerDraft, type ToolDraft } from './agentForm.ts';
import { type ToolRow, ToolRulesTable } from './ToolRulesTable.tsx';
import {
    ALLOW_ALL,
    defaultSetting,
    settingOf,
    type ToolRules,
    withDefaults,
    withoutTool,
    withSetting,
} from './toolRules.ts';

const useStyles = makeStyles({ add: { display: 'flex', gap: '8px', marginTop: '8px', maxWidth: '420px' } });

function ServerTools({ rules, onChange }: { rules: ToolRules; onChange: (rules: ToolRules) => void }) {
    const styles = useStyles();
    const isEditing = useIsEditing();
    const [name, setName] = useState('');
    const isKnown = rules.configs.some((config) => config.name === name.trim());
    const add = () => {
        onChange({ ...rules, configs: [...rules.configs, { name: name.trim() }] });
        setName('');
    };
    const rows: ToolRow[] = [
        {
            name: rules.configs.length === 0 ? 'All tools' : 'Every other tool',
            setting: defaultSetting(rules),
            onChange: (change) => onChange(withDefaults(rules, change)),
        },
        ...rules.configs.map((config) => ({
            name: config.name,
            setting: settingOf(rules, config.name),
            onChange: (change: Parameters<typeof withSetting>[2]) => onChange(withSetting(rules, config.name, change)),
            onRemove: () => onChange(withoutTool(rules, config.name)),
        })),
    ];
    return (
        <ToolRulesTable
            label="Tools of the server"
            rows={rows}
            footer={
                isEditing && (
                    <div className={styles.add}>
                        <Input
                            aria-label="Name of a tool with a setting of its own"
                            placeholder="Name of a tool"
                            value={name}
                            onChange={(_, data) => setName(data.value)}
                        />
                        <Button disabled={name.trim() === '' || isKnown} onClick={add}>
                            Set one tool
                        </Button>
                    </div>
                )
            }
        />
    );
}

type Parts = Pick<AgentForm, 'servers' | 'tools'>;

/** The agent's MCP servers, each with the toolset that offers its tools. */
export function McpServers({ servers, tools, onChange }: Parts & { onChange: (parts: Parts) => void }) {
    const { row, grow, rowCentered } = useLayoutStyles();
    const isEditing = useIsEditing();
    const belongsTo = (server: ServerDraft) => (tool: ToolDraft) =>
        tool.kind === 'mcp' && tool.serverKey === server.key;
    const changeServer = (server: ServerDraft, change: Partial<ServerDraft>) =>
        onChange({ tools, servers: servers.map((other) => (other === server ? { ...server, ...change } : other)) });
    const add = () => {
        const server = { key: newKey(), name: '', url: '' };
        const toolset: ToolDraft = { kind: 'mcp', key: newKey(), serverKey: server.key, rules: ALLOW_ALL };
        onChange({ servers: [...servers, server], tools: [...tools, toolset] });
    };
    return (
        <Section
            title="MCP servers"
            about="Switchboard calls them for the agent. The credentials come from the vaults of the deployment, matched by address."
        >
            {servers.map((server) => {
                const toolset = tools.find(belongsTo(server));
                const others = tools.filter((tool) => !belongsTo(server)(tool));
                return (
                    <ItemCard
                        key={server.key}
                        name={server.name || 'this server'}
                        onRemove={() =>
                            onChange({ servers: servers.filter((other) => other !== server), tools: others })
                        }
                    >
                        <div className={row}>
                            <TextField
                                label="Name"
                                isRequired
                                value={server.name}
                                hint="Letters, digits, - and _"
                                onChange={(name) => changeServer(server, { name })}
                            />
                            <TextField
                                className={grow}
                                label="Address"
                                isRequired
                                type="url"
                                placeholder="https://mcp.example.com/mcp"
                                value={server.url}
                                onChange={(url) => changeServer(server, { url })}
                            />
                        </div>
                        <SwitchField
                            label="The agent may use its tools"
                            value={toolset !== undefined}
                            onChange={(isOn) => {
                                const added: ToolDraft = {
                                    kind: 'mcp',
                                    key: newKey(),
                                    serverKey: server.key,
                                    rules: ALLOW_ALL,
                                };
                                onChange({ servers, tools: isOn ? [...tools, added] : others });
                            }}
                        />
                        {toolset?.kind === 'mcp' && (
                            <ServerTools
                                rules={toolset.rules}
                                onChange={(rules) =>
                                    onChange({
                                        servers,
                                        tools: tools.map((tool) => (tool === toolset ? { ...toolset, rules } : tool)),
                                    })
                                }
                            />
                        )}
                    </ItemCard>
                );
            })}
            {isEditing && (
                <div className={rowCentered}>
                    <Button icon={<AddRegular />} onClick={add}>
                        Add MCP server
                    </Button>
                </div>
            )}
        </Section>
    );
}
