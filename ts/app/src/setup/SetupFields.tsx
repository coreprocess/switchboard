import type { Setup } from '@this/switchboard-api/types.ts';
import { ModelField } from '../models/ModelField.tsx';
import { AreaField, SwitchField } from '../ui/fields.tsx';
import { Section } from '../ui/Section.tsx';
import { DEVIATION_NAMES } from './deviations.ts';
import { EnvironmentField } from './EnvironmentField.tsx';
import { MemoryList } from './MemoryList.tsx';
import { ProfessionList } from './ProfessionList.tsx';
import { SkillList } from './SkillList.tsx';
import { ABOUT } from './words.ts';

type Props = { value: Setup; onChange: (change: Partial<Setup>) => void };

/** Everything an agent works with, where nothing is inherited. */
export function SetupFields({ value, onChange }: Props) {
    return (
        <>
            <Section title={DEVIATION_NAMES.model}>
                <ModelField value={value.model} onChange={(model) => onChange({ model })} />
            </Section>
            <Section title={DEVIATION_NAMES.environment_id} about={ABOUT.environment}>
                <EnvironmentField
                    value={value.environment_id}
                    onChange={(environment_id) => onChange({ environment_id })}
                />
            </Section>
            <Section title={DEVIATION_NAMES.system} about={ABOUT.system}>
                <AreaField
                    label="Text"
                    rows={14}
                    isMonospace
                    value={value.system ?? ''}
                    onChange={(system) => onChange({ system })}
                />
            </Section>
            <Section title={DEVIATION_NAMES.skill_ids} about={ABOUT.skills}>
                <SkillList value={value.skill_ids ?? []} onChange={(skill_ids) => onChange({ skill_ids })} />
            </Section>
            <Section title={DEVIATION_NAMES.memory} about={ABOUT.memory}>
                <MemoryList value={value.memory ?? []} onChange={(memory) => onChange({ memory })} />
            </Section>
            <Section title={DEVIATION_NAMES.profession_ids} about={ABOUT.professions}>
                <ProfessionList
                    value={value.profession_ids ?? []}
                    onChange={(profession_ids) => onChange({ profession_ids })}
                />
            </Section>
            <Section title="Reach">
                <SwitchField
                    label={DEVIATION_NAMES.reachable_over_mcp}
                    hint={ABOUT.reachable}
                    value={value.reachable_over_mcp ?? false}
                    onChange={(reachable_over_mcp) => onChange({ reachable_over_mcp })}
                />
                <SwitchField
                    label={DEVIATION_NAMES.reads_histories}
                    hint={ABOUT.histories}
                    value={value.reads_histories ?? false}
                    onChange={(reads_histories) => onChange({ reads_histories })}
                />
            </Section>
        </>
    );
}
