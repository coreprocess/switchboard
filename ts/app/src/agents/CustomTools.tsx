import { Button } from '@fluentui/react-components';
import { AddRegular } from '@fluentui/react-icons';
import { useIsEditing } from '../ui/Editing.ts';
import { AreaField, TextField } from '../ui/fields.tsx';
import { ItemCard } from '../ui/ItemCard.tsx';
import { Section } from '../ui/Section.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { newCustomTool, schemaProblem, type ToolDraft } from './agentForm.ts';

type CustomTool = Extract<ToolDraft, { kind: 'custom' }>;
type Props = { tools: ToolDraft[]; onChange: (tools: ToolDraft[]) => void };

export function CustomTools({ tools, onChange }: Props) {
    const { rowCentered } = useLayoutStyles();
    const isEditing = useIsEditing();
    const change = (tool: CustomTool, part: Partial<CustomTool>) =>
        onChange(tools.map((other) => (other === tool ? { ...tool, ...part } : other)));
    return (
        <Section
            title="Custom tools"
            about="Tools that whoever started the session carries out. The session waits for each result."
        >
            {tools
                .filter((tool) => tool.kind === 'custom')
                .map((tool) => (
                    <ItemCard
                        key={tool.key}
                        name={tool.name || 'this tool'}
                        onRemove={() => onChange(tools.filter((other) => other !== tool))}
                    >
                        <TextField
                            label="Name"
                            isRequired
                            value={tool.name}
                            hint="Letters, digits, - and _"
                            onChange={(name) => change(tool, { name })}
                        />
                        <AreaField
                            label="Description"
                            value={tool.description}
                            hint="Tells the agent what the tool does and when to use it."
                            onChange={(description) => change(tool, { description })}
                        />
                        <AreaField
                            label="Input schema (JSON schema)"
                            isMonospace
                            rows={8}
                            value={tool.schema}
                            problem={schemaProblem(tool.schema)}
                            onChange={(schema) => change(tool, { schema })}
                        />
                    </ItemCard>
                ))}
            {isEditing && (
                <div className={rowCentered}>
                    <Button icon={<AddRegular />} onClick={() => onChange([...tools, newCustomTool()])}>
                        Add custom tool
                    </Button>
                </div>
            )}
        </Section>
    );
}
