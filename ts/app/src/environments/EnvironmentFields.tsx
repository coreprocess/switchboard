import { Field, MessageBar, MessageBarBody, Radio, RadioGroup } from '@fluentui/react-components';
import { useIsAdmin } from '../signin/SignInContext.ts';
import { useIsEditing } from '../ui/Editing.ts';
import { LinesField, SwitchField, TextField } from '../ui/fields.tsx';
import { hostProblem } from '../ui/hosts.ts';
import { Section } from '../ui/Section.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { BuiltInTools } from './BuiltInTools.tsx';
import { type EnvironmentForm, lacksPackageHosts, packageProblem } from './environmentForm.ts';
import { McpServers } from './McpServers.tsx';

const MANAGERS = [
    { key: 'apt', label: 'apt (Ubuntu)', placeholder: 'jq' },
    { key: 'npm', label: 'npm (Node.js)', placeholder: 'typescript' },
    { key: 'pip', label: 'pip (Python)', placeholder: 'duckdb==1.4.0' },
] as const;

type Props = { form: EnvironmentForm; onChange: (change: Partial<EnvironmentForm>) => void };

export function EnvironmentFields({ form, onChange }: Props) {
    const { row, grow } = useLayoutStyles();
    const isEditing = useIsEditing();
    const isAdmin = useIsAdmin();
    return (
        <>
            <Section title="Environment">
                <TextField label="Name" isRequired value={form.name} onChange={(name) => onChange({ name })} />
                <TextField
                    label="Description"
                    value={form.description}
                    onChange={(description) => onChange({ description })}
                />
            </Section>
            <Section
                title="Packages"
                about="Installed when a sandbox is created, one name per line. After a change, agents get a new sandbox."
            >
                <div className={row}>
                    {MANAGERS.map(({ key, label, placeholder }) => (
                        <LinesField
                            key={key}
                            className={grow}
                            label={label}
                            placeholder={placeholder}
                            value={form[key]}
                            problem={packageProblem(form[key])}
                            onChange={(names) => onChange({ [key]: names })}
                        />
                    ))}
                </div>
            </Section>
            <Section title="Network">
                <Field
                    label="What the sandbox reaches"
                    hint={
                        isEditing && !isAdmin
                            ? 'Only administrators of Switchboard open the whole internet.'
                            : undefined
                    }
                >
                    <RadioGroup
                        disabled={!isEditing}
                        value={form.isLimited ? 'limited' : 'unrestricted'}
                        onChange={(_, data) => onChange({ isLimited: data.value === 'limited' })}
                    >
                        <Radio value="limited" label="Only the hosts named here" />
                        <Radio value="unrestricted" label="The whole internet" disabled={!isAdmin} />
                    </RadioGroup>
                </Field>
                {form.isLimited && (
                    <>
                        <LinesField
                            label="Allowed hosts"
                            hint="One per line: example.com, or *.example.com for every name below it."
                            rows={4}
                            value={form.hosts}
                            problem={hostProblem(form.hosts)}
                            onChange={(hosts) => onChange({ hosts })}
                        />
                        <SwitchField
                            label="Also the hosts package managers load from"
                            value={form.allowsPackageManagers}
                            onChange={(allowsPackageManagers) => onChange({ allowsPackageManagers })}
                        />
                        <SwitchField
                            label="Also the hosts of the MCP servers below"
                            value={form.allowsMcpServers}
                            onChange={(allowsMcpServers) => onChange({ allowsMcpServers })}
                        />
                    </>
                )}
                {lacksPackageHosts(form) && (
                    <MessageBar intent="warning" layout="multiline">
                        <MessageBarBody>
                            The packages cannot be installed: allow the hosts of package managers.
                        </MessageBarBody>
                    </MessageBar>
                )}
            </Section>
            <BuiltInTools rules={form.tools} onChange={(tools) => onChange({ tools })} />
            <McpServers servers={form.servers} onChange={(servers) => onChange({ servers })} />
        </>
    );
}
