import { ModelField } from '../models/ModelField.tsx';
import { AreaField, TextField } from '../ui/fields.tsx';
import { formatCount } from '../ui/format.ts';
import { MetadataField } from '../ui/MetadataField.tsx';
import { Section } from '../ui/Section.tsx';
import { AgentSkills } from './AgentSkills.tsx';
import type { AgentForm } from './agentForm.ts';
import { BuiltInTools } from './BuiltInTools.tsx';
import { CustomTools } from './CustomTools.tsx';
import { McpServers } from './McpServers.tsx';
import { OtherAgents } from './OtherAgents.tsx';

type Props = { form: AgentForm; agentId?: string; onChange: (change: Partial<AgentForm>) => void };

/** Everything that makes an agent. */
export function AgentFields({ form, agentId, onChange }: Props) {
    const { tools } = form;
    return (
        <>
            <Section title="Agent">
                <TextField label="Name" isRequired value={form.name} onChange={(name) => onChange({ name })} />
                <TextField
                    label="Description"
                    value={form.description}
                    hint="Other agents read it to decide when to bring in this one."
                    onChange={(description) => onChange({ description })}
                />
                <ModelField label="Model" value={form.model} onChange={(model) => onChange({ model })} />
            </Section>
            <Section title="Instructions">
                <AreaField
                    label="What the agent is for, and how it works"
                    isMonospace
                    rows={22}
                    value={form.system}
                    hint={`${formatCount(form.system.length)} characters. Markdown is fine.`}
                    onChange={(system) => onChange({ system })}
                />
            </Section>
            <BuiltInTools tools={tools} onChange={(changed) => onChange({ tools: changed })} />
            <McpServers servers={form.servers} tools={tools} onChange={onChange} />
            <CustomTools tools={tools} onChange={(changed) => onChange({ tools: changed })} />
            <AgentSkills value={form.skills} onChange={(skills) => onChange({ skills })} />
            <OtherAgents {...form} agentId={agentId} onChange={onChange} />
            <Section title="Metadata" about="Names and values of your own. Agents do not see them.">
                <MetadataField value={form.metadata} onChange={(metadata) => onChange({ metadata })} />
            </Section>
        </>
    );
}
