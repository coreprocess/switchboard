import { Button, Input, makeStyles } from '@fluentui/react-components';
import { AddRegular } from '@fluentui/react-icons';
import { useState } from 'react';
import { useIsEditing } from '../ui/Editing.ts';
import { TextField } from '../ui/fields.tsx';
import { ItemCard } from '../ui/ItemCard.tsx';
import { Section } from '../ui/Section.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { newServer, type ServerDraft } from './environmentForm.ts';
import { type ToolRow, ToolRulesTable } from './ToolRulesTable.tsx';
import { defaultSetting, settingOf, type ToolRules, withDefaults, withoutTool, withSetting } from './toolRules.ts';

const useStyles = makeStyles({ add: { display: 'flex', gap: '8px', marginTop: '8px', maxWidth: '420px' } });

function ServerTools({ rules, onChange }: { rules: ToolRules; onChange: (rules: ToolRules) => void }) {
    const styles = useStyles();
    const isEditing = useIsEditing();
    const [name, setName] = useState('');
    const isKnown = rules.tools.some((rule) => rule.name === name.trim());
    const add = () => {
        onChange({ ...rules, tools: [...rules.tools, { name: name.trim() }] });
        setName('');
    };
    const rows: ToolRow[] = [
        {
            name: rules.tools.length === 0 ? 'All tools' : 'Every other tool',
            setting: defaultSetting(rules),
            onChange: (change) => onChange(withDefaults(rules, change)),
        },
        ...rules.tools.map((rule) => ({
            name: rule.name,
            setting: settingOf(rules, rule.name),
            onChange: (change: Parameters<typeof withSetting>[2]) => onChange(withSetting(rules, rule.name, change)),
            onRemove: () => onChange(withoutTool(rules, rule.name)),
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

type Props = { servers: ServerDraft[]; onChange: (servers: ServerDraft[]) => void };

/** The environment's MCP servers, each with the switches of its tools. */
export function McpServers({ servers, onChange }: Props) {
    const { row, grow, rowCentered } = useLayoutStyles();
    const isEditing = useIsEditing();
    const change = (server: ServerDraft, part: Partial<ServerDraft>) =>
        onChange(servers.map((other) => (other === server ? { ...server, ...part } : other)));
    return (
        <Section
            title="MCP servers"
            about="Switchboard calls them for the agents, with the credential below that names the same address."
        >
            {servers.map((server) => (
                <ItemCard
                    key={server.key}
                    name={server.name || 'this server'}
                    onRemove={() => onChange(servers.filter((other) => other !== server))}
                >
                    <div className={row}>
                        <TextField
                            label="Name"
                            isRequired
                            value={server.name}
                            hint="Letters, digits, - and _"
                            onChange={(name) => change(server, { name })}
                        />
                        <TextField
                            className={grow}
                            label="Address"
                            isRequired
                            type="url"
                            placeholder="https://mcp.example.com/mcp"
                            hint="One that an administrator allowed for this workspace."
                            value={server.url}
                            onChange={(url) => change(server, { url })}
                        />
                    </div>
                    <ServerTools rules={server.rules} onChange={(rules) => change(server, { rules })} />
                </ItemCard>
            ))}
            {isEditing && (
                <div className={rowCentered}>
                    <Button icon={<AddRegular />} onClick={() => onChange([...servers, newServer()])}>
                        Add MCP server
                    </Button>
                </div>
            )}
        </Section>
    );
}
