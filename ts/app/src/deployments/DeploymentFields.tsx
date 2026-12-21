import { Button, MessageBar, MessageBarBody, Tag, TagGroup } from '@fluentui/react-components';
import { useQuery } from '@tanstack/react-query';
import { VersionField } from '../agents/VersionField.tsx';
import { agentsQuery, environmentsQuery, vaultsQuery } from '../queries.ts';
import { useIsAdmin } from '../signin/SignInContext.ts';
import { useSpace } from '../spaces/SpaceContext.ts';
import { AddChoice } from '../ui/AddChoice.tsx';
import { useIsEditing } from '../ui/Editing.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { AreaField, ChoiceField, SwitchField, TextField } from '../ui/fields.tsx';
import { MetadataField } from '../ui/MetadataField.tsx';
import { Section } from '../ui/Section.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { DeploymentResources } from './DeploymentResources.tsx';
import type { DeploymentForm } from './deploymentForm.ts';
import { useModelProblems } from './useModelProblems.ts';

type Props = { form: DeploymentForm; onChange: (change: Partial<DeploymentForm>) => void };

type Named = { id: string; name: string; archived_at?: string | null };

/** What can be chosen, and what is chosen already even when it was archived since. */
function choicesOf(things: Named[] | undefined, chosen: string) {
    return (things ?? [])
        .filter(({ id, archived_at }) => !archived_at || id === chosen)
        .map(({ id, name, archived_at }) => ({ value: id, label: archived_at ? `${name} (archived)` : name }));
}

function Vaults({ value, onChange }: { value: string[]; onChange: (value: string[]) => void }) {
    const isEditing = useIsEditing();
    const { quiet } = useLayoutStyles();
    const vaults = useQuery(vaultsQuery(useSpace().id, true));
    const nameOf = (id: string) => vaults.data?.find((vault) => vault.id === id)?.display_name ?? id;
    const free = (vaults.data ?? []).filter(({ id, archived_at }) => !archived_at && !value.includes(id));
    return (
        <Section
            title="Vaults"
            about="Their credentials are used for the agent’s MCP servers and for requests of its scripts. The agent never sees them."
        >
            <ErrorMessage error={vaults.error} />
            {value.length === 0 ? (
                <span className={quiet}>None</span>
            ) : (
                <TagGroup
                    aria-label="Chosen vaults"
                    onDismiss={(_, data) => onChange(value.filter((id) => id !== data.value))}
                >
                    {value.map((id) => (
                        <Tag
                            key={id}
                            value={id}
                            dismissible={isEditing}
                            dismissIcon={{ 'aria-label': `Remove ${nameOf(id)}` }}
                        >
                            {nameOf(id)}
                        </Tag>
                    ))}
                </TagGroup>
            )}
            <AddChoice
                label="Add a vault"
                empty="No other vaults"
                choices={free.map(({ id, display_name }) => ({ value: id, label: display_name }))}
                onAdd={(id) => onChange([...value, id])}
            />
        </Section>
    );
}

export function DeploymentFields({ form, onChange }: Props) {
    const { row, grow, rowCentered } = useLayoutStyles();
    const isEditing = useIsEditing();
    const isAdmin = useIsAdmin();
    const space = useSpace();
    const agents = useQuery(agentsQuery(space.id, true));
    const environments = useQuery(environmentsQuery(space.id, true));
    const problems = useModelProblems(form);
    const agent = agents.data?.find(({ id }) => id === form.agent.id);
    return (
        <>
            <Section title="Deployment">
                <TextField label="Name" isRequired value={form.name} onChange={(name) => onChange({ name })} />
                <TextField
                    label="Description"
                    value={form.description}
                    onChange={(description) => onChange({ description })}
                />
                <ErrorMessage error={agents.error ?? environments.error} />
                <div className={row}>
                    <ChoiceField
                        className={grow}
                        label="Agent"
                        isRequired
                        placeholder="Choose an agent"
                        choices={choicesOf(agents.data, form.agent.id)}
                        value={form.agent.id}
                        onChange={(id) => onChange({ agent: { id } })}
                    />
                    <VersionField
                        label="Version of the agent"
                        latest={agent?.version}
                        value={form.agent.version}
                        onChange={(version) => onChange({ agent: { id: form.agent.id, version } })}
                    />
                </div>
                <ChoiceField
                    label="Environment"
                    isRequired
                    placeholder="Choose an environment"
                    choices={choicesOf(environments.data, form.environmentId)}
                    value={form.environmentId}
                    onChange={(environmentId) => onChange({ environmentId })}
                />
                <TextField
                    label="Budget per session"
                    type="number"
                    contentBefore="$"
                    placeholder="No limit"
                    hint="The most a session may cost at list prices. The agent stops when it is used up."
                    value={form.budget}
                    onChange={(budget) => onChange({ budget })}
                />
                {problems.map((problem) => (
                    <MessageBar key={problem} intent="warning" layout="multiline">
                        <MessageBarBody>{problem}</MessageBarBody>
                    </MessageBar>
                ))}
            </Section>
            <Section title="First message">
                <AreaField
                    label="What every session is told first"
                    rows={5}
                    hint="Optional. The message of whoever starts the session follows."
                    value={form.opening}
                    onChange={(opening) => onChange({ opening })}
                />
                {form.openingFiles.length > 0 && (
                    <div className={rowCentered}>
                        <span>
                            {form.openingFiles.length === 1
                                ? 'One file comes with it.'
                                : `${form.openingFiles.length} files come with it.`}
                        </span>
                        {isEditing && (
                            <Button size="small" onClick={() => onChange({ openingFiles: [] })}>
                                Remove files
                            </Button>
                        )}
                    </div>
                )}
            </Section>
            <Vaults value={form.vaultIds} onChange={(vaultIds) => onChange({ vaultIds })} />
            <DeploymentResources value={form.resources} onChange={(resources) => onChange({ resources })} />
            <Section
                title="Local agents"
                about="People's local agents, such as Claude Code, talk to deployments over Switchboard's MCP server. What an agent answers there goes on to the local agent's model, outside Switchboard."
            >
                <SwitchField
                    label="Local agents can talk to this deployment"
                    hint={
                        isAdmin
                            ? 'A local agent also needs its person’s right to run agents in this workspace. Once this is on, only administrators change the deployment.'
                            : 'Only administrators of Switchboard decide this.'
                    }
                    isDisabled={!isAdmin}
                    value={form.forLocalAgents}
                    onChange={(forLocalAgents) => onChange({ forLocalAgents })}
                />
            </Section>
            <Section title="Metadata" about="Names and values of your own. Agents do not see them.">
                <MetadataField value={form.metadata} onChange={(metadata) => onChange({ metadata })} />
            </Section>
        </>
    );
}
