import type { Deviations, Setup } from '@this/switchboard-api/types.ts';
import type { ComponentType } from 'react';
import { AreaField } from '../ui/fields.tsx';
import { Section } from '../ui/Section.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { ChangeSection } from './ChangeSection.tsx';
import { Differs } from './Differs.tsx';
import { DEVIATION_NAMES, itself, listWithMode, modeOf, storeOf, textWithMode } from './deviations.ts';
import { InheritedEnvironment } from './EnvironmentField.tsx';
import { InheritedModel } from './InheritedModel.tsx';
import { InheritedSwitch } from './InheritedSwitch.tsx';
import { MemoryList } from './MemoryList.tsx';
import { type IdListProps } from './NamedList.tsx';
import { ProfessionList } from './ProfessionList.tsx';
import { SkillList } from './SkillList.tsx';
import { ABOUT } from './words.ts';

type Props = {
    inherited: Setup;
    /** Where it is inherited from, in words: “the profession “ops””. */
    from: string;
    value: Deviations;
    onChange: (change: Deviations) => void;
};

const nothing = () => undefined;

function SystemPrompt({ inherited, from, value, onChange }: Props) {
    const { system } = value;
    const text = inherited.system ?? '';
    const mode = modeOf(system);
    return (
        <ChangeSection
            title={DEVIATION_NAMES.system}
            about={ABOUT.system}
            from={from}
            mode={mode}
            onMode={(next) => onChange({ system: textWithMode(text, system, next) })}
            inherited={
                <AreaField
                    label="Text"
                    rows={Math.min(text.split('\n').length + 1, 12)}
                    isMonospace
                    value={text === '' ? 'No text' : text}
                    onChange={nothing}
                />
            }
        >
            {system && (
                <AreaField
                    label={mode === 'extend' ? 'Text that follows the inherited one' : 'Text'}
                    rows={mode === 'extend' ? 6 : 14}
                    isMonospace
                    value={system.text}
                    onChange={(changed) => onChange({ system: { type: system.type, text: changed } })}
                />
            )}
        </ChangeSection>
    );
}

type ListProps = Props & {
    field: 'skill_ids' | 'profession_ids';
    about: string;
    List: ComponentType<IdListProps>;
};

function IdChange({ inherited, from, value, onChange, field, about, List }: ListProps) {
    const change = value[field];
    const own = inherited[field] ?? [];
    return (
        <ChangeSection
            title={DEVIATION_NAMES[field]}
            about={about}
            from={from}
            mode={modeOf(change)}
            onMode={(next) => onChange({ [field]: listWithMode(own, change, next, itself) })}
            inherited={<List value={own} onChange={nothing} />}
        >
            {change && (
                <List
                    value={change.items}
                    taken={change.type === 'extend' ? own : []}
                    onChange={(items) => onChange({ [field]: { type: change.type, items } })}
                />
            )}
        </ChangeSection>
    );
}

function MemoryChange({ inherited, from, value, onChange }: Props) {
    const { memory } = value;
    const own = inherited.memory ?? [];
    return (
        <ChangeSection
            title={DEVIATION_NAMES.memory}
            about={ABOUT.memory}
            from={from}
            mode={modeOf(memory)}
            onMode={(next) => onChange({ memory: listWithMode(own, memory, next, storeOf) })}
            inherited={<MemoryList value={own} onChange={nothing} />}
        >
            {memory && (
                <MemoryList
                    value={memory.items}
                    onChange={(items) => onChange({ memory: { type: memory.type, items } })}
                />
            )}
        </ChangeSection>
    );
}

type ResetProps = Pick<Props, 'value' | 'onChange'> & { fields: (keyof Deviations)[] };

/** Marks for several small fields that share a section. */
function Marks({ value, onChange, fields }: ResetProps) {
    const { rowCentered } = useLayoutStyles();
    return (
        <div className={rowCentered}>
            {fields.map((field) => (
                <Differs
                    key={field}
                    what={DEVIATION_NAMES[field]}
                    differs={value[field] !== undefined && value[field] !== null}
                    onReset={() => onChange({ [field]: undefined })}
                />
            ))}
        </div>
    );
}

export function ModelDeviation({ inherited, from, value, onChange }: Props) {
    return (
        <Section
            title={DEVIATION_NAMES.model}
            actions={<Marks value={value} onChange={onChange} fields={['model', 'effort']} />}
        >
            <InheritedModel inherited={inherited.model} from={from} value={value} onChange={onChange} />
        </Section>
    );
}

/** What an agent inherits apart from its model, and how it differs. */
export function OtherDeviations(props: Props) {
    const { inherited, from, value, onChange } = props;
    const { row, grow } = useLayoutStyles();
    return (
        <>
            <Section
                title={DEVIATION_NAMES.environment_id}
                about={ABOUT.environment}
                actions={<Marks value={value} onChange={onChange} fields={['environment_id']} />}
            >
                <InheritedEnvironment
                    inherited={inherited.environment_id}
                    from={from}
                    value={value.environment_id ?? undefined}
                    onChange={(environment_id) => onChange({ environment_id })}
                />
            </Section>
            <SystemPrompt {...props} />
            <IdChange {...props} field="skill_ids" about={ABOUT.skills} List={SkillList} />
            <MemoryChange {...props} />
            <IdChange {...props} field="profession_ids" about={ABOUT.professions} List={ProfessionList} />
            <Section
                title="Reach"
                actions={<Marks value={value} onChange={onChange} fields={['reachable_over_mcp', 'reads_histories']} />}
            >
                <div className={row}>
                    <InheritedSwitch
                        className={grow}
                        label={DEVIATION_NAMES.reachable_over_mcp}
                        hint={ABOUT.reachable}
                        inherited={inherited.reachable_over_mcp ?? false}
                        from={from}
                        value={value.reachable_over_mcp ?? undefined}
                        onChange={(reachable_over_mcp) => onChange({ reachable_over_mcp })}
                    />
                    <InheritedSwitch
                        className={grow}
                        label={DEVIATION_NAMES.reads_histories}
                        hint={ABOUT.histories}
                        inherited={inherited.reads_histories ?? false}
                        from={from}
                        value={value.reads_histories ?? undefined}
                        onChange={(reads_histories) => onChange({ reads_histories })}
                    />
                </div>
            </Section>
        </>
    );
}
