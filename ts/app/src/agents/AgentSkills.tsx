import { makeStyles, tokens } from '@fluentui/react-components';
import { useQuery } from '@tanstack/react-query';
import type { SkillRef } from '@this/switchboard-api/types.ts';
import { skillsQuery } from '../queries.ts';
import { useSpace } from '../spaces/SpaceContext.ts';
import { AddChoice } from '../ui/AddChoice.tsx';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { ItemCard } from '../ui/ItemCard.tsx';
import { Section } from '../ui/Section.tsx';
import { TextLink } from '../ui/TextLink.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { VersionField } from './VersionField.tsx';

const useStyles = makeStyles({ name: { fontWeight: tokens.fontWeightSemibold } });

type Props = { value: SkillRef[]; onChange: (value: SkillRef[]) => void };

export function AgentSkills({ value, onChange }: Props) {
    const styles = useStyles();
    const { row, grow, small } = useLayoutStyles();
    const skills = useQuery(skillsQuery(useSpace().id));
    const unused = (skills.data ?? []).filter(({ id }) => !value.some(({ skill_id }) => skill_id === id));
    return (
        <Section title="Skills" about="Folders with instructions the agent reads when a task calls for them.">
            <ErrorMessage error={skills.error} />
            {value.map((reference) => {
                const skill = skills.data?.find(({ id }) => id === reference.skill_id);
                const name = skill?.name ?? reference.skill_id;
                return (
                    <ItemCard
                        key={reference.skill_id}
                        name={name}
                        onRemove={() => onChange(value.filter((other) => other !== reference))}
                    >
                        <div className={row}>
                            <div className={grow}>
                                <span className={styles.name}>
                                    <TextLink to={`/skills/${reference.skill_id}`}>{name}</TextLink>
                                </span>
                                <div className={small}>
                                    {skills.data !== undefined && skill === undefined
                                        ? 'This skill does not exist any more; sessions cannot start with it.'
                                        : skill?.description}
                                </div>
                            </div>
                            <VersionField
                                label={`Version of ${name}`}
                                latest={skill?.latest_version}
                                value={reference.version}
                                onChange={(version) =>
                                    onChange(
                                        value.map((other) => (other === reference ? { ...other, version } : other))
                                    )
                                }
                            />
                        </div>
                    </ItemCard>
                );
            })}
            <AddChoice
                label="Add a skill"
                empty="No other skills"
                choices={unused.map(({ id, name }) => ({ value: id, label: name }))}
                onAdd={(id) => onChange([...value, { skill_id: id }])}
            />
        </Section>
    );
}
