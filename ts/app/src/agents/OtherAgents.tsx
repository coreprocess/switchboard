import { makeStyles, mergeClasses, tokens } from '@fluentui/react-components';
import { useQuery } from '@tanstack/react-query';
import { ModelField } from '../models/ModelField.tsx';
import { agentsQuery } from '../queries.ts';
import { useSpace } from '../spaces/SpaceContext.ts';
import { AddChoice } from '../ui/AddChoice.tsx';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { SwitchField } from '../ui/fields.tsx';
import { ItemCard } from '../ui/ItemCard.tsx';
import { Section } from '../ui/Section.tsx';
import { TextLink } from '../ui/TextLink.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import type { AgentForm } from './agentForm.ts';
import { VersionField } from './VersionField.tsx';

const useStyles = makeStyles({ name: { fontWeight: tokens.fontWeightSemibold } });

type Parts = Pick<AgentForm, 'advisor' | 'inlineSubagents' | 'subagents'>;
type Props = Parts & {
    /** The agent being edited, which cannot be its own subagent. */
    agentId?: string;
    onChange: (parts: Partial<Parts>) => void;
};

/** Other models and agents the agent may bring in. */
export function OtherAgents({ advisor, inlineSubagents, subagents, agentId, onChange }: Props) {
    const styles = useStyles();
    const { row, grow, small, flush } = useLayoutStyles();
    const agents = useQuery(agentsQuery(useSpace().id, true));
    const choices = (agents.data ?? []).filter(
        ({ id, archived_at }) => !archived_at && id !== agentId && !subagents.some((subagent) => subagent.id === id)
    );
    return (
        <Section
            title="Other agents"
            about="Subagents work on parts of the task in conversations of their own, in the same sandbox."
        >
            <SwitchField
                label="Advisor: the agent may ask another model for advice"
                value={advisor !== undefined}
                onChange={(isOn) => onChange({ advisor: isOn ? { id: '' } : undefined })}
            />
            {advisor !== undefined && (
                <ModelField
                    label="Advisor model"
                    value={advisor}
                    onChange={(changed) => onChange({ advisor: changed })}
                />
            )}
            <SwitchField
                label="The agent may start subagents with instructions it writes itself"
                value={inlineSubagents}
                onChange={(isOn) => onChange({ inlineSubagents: isOn })}
            />
            <p className={mergeClasses(flush, small)}>Agents it may start by name:</p>
            <ErrorMessage error={agents.error} />
            {subagents.map((reference) => {
                const agent = agents.data?.find(({ id }) => id === reference.id);
                const name = agent?.name ?? reference.id;
                return (
                    <ItemCard
                        key={reference.id}
                        name={name}
                        onRemove={() => onChange({ subagents: subagents.filter((other) => other !== reference) })}
                    >
                        <div className={row}>
                            <div className={grow}>
                                <span className={styles.name}>
                                    <TextLink to={`/agents/${reference.id}`}>{name}</TextLink>
                                </span>
                                <div className={small}>
                                    {agent?.archived_at
                                        ? 'This agent is archived; sessions cannot start with it.'
                                        : agent?.description ||
                                          'Without a description the agent does not know what it is for.'}
                                </div>
                            </div>
                            <VersionField
                                label={`Version of ${name}`}
                                latest={agent?.version}
                                value={reference.version}
                                onChange={(version) =>
                                    onChange({
                                        subagents: subagents.map((other) =>
                                            other === reference ? { ...other, version } : other
                                        ),
                                    })
                                }
                            />
                        </div>
                    </ItemCard>
                );
            })}
            <AddChoice
                label="Add an agent"
                empty="No other agents"
                choices={choices.map(({ id, name }) => ({ value: id, label: name }))}
                onAdd={(id) => onChange({ subagents: [...subagents, { id }] })}
            />
        </Section>
    );
}
