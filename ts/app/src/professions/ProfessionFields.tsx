import { BudgetFields } from '../budget/BudgetFields.tsx';
import { SetupFields } from '../setup/SetupFields.tsx';
import { TextField } from '../ui/fields.tsx';
import { Section } from '../ui/Section.tsx';
import { PROFESSION_NAMES, type ProfessionForm } from './professionForm.ts';

type Props = { form: ProfessionForm; onChange: (change: Partial<ProfessionForm>) => void };

export function ProfessionFields({ form, onChange }: Props) {
    return (
        <>
            <Section title="Profession">
                <TextField
                    label={PROFESSION_NAMES.name}
                    isRequired
                    value={form.name}
                    onChange={(name) => onChange({ name })}
                />
                <TextField
                    label={PROFESSION_NAMES.description}
                    hint="Helps people and agents choose the right profession."
                    value={form.description}
                    onChange={(description) => onChange({ description })}
                />
            </Section>
            <SetupFields value={form} onChange={({ system, ...change }) => onChange({ ...change, ...text(system) })} />
            <Section
                title={PROFESSION_NAMES.budget}
                about="The most a crew may cost at list prices when its lead has this profession: all its agents together. Agents of a crew that used it up wait until there is more."
            >
                <BudgetFields hint="Empty: no limit." value={form.budget} onChange={(budget) => onChange({ budget })} />
            </Section>
        </>
    );
}

function text(system: string | null | undefined): Partial<ProfessionForm> {
    return typeof system === 'string' ? { system } : {};
}
