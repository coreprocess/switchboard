import type { ReactNode } from 'react';
import { Disclosure } from '../ui/Disclosure.tsx';
import { EditingContext } from '../ui/Editing.ts';
import { ChoiceField } from '../ui/fields.tsx';
import { Section } from '../ui/Section.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { Differs } from './Differs.tsx';
import type { Mode } from './deviations.ts';

type Props = {
    title: string;
    about: string;
    /** Where it is inherited from, in words. */
    from: string;
    mode: Mode;
    onMode: (mode: Mode) => void;
    /** What is inherited, to read. */
    inherited: ReactNode;
    /** The fields for what is added, or for what replaces the inherited. */
    children: ReactNode;
};

/** A part of a setup that is inherited, added to or replaced. */
export function ChangeSection({ title, about, from, mode, onMode, inherited, children }: Props) {
    const { column, small } = useLayoutStyles();
    const shown = <EditingContext value={false}>{inherited}</EditingContext>;
    return (
        <Section
            title={title}
            about={about}
            actions={<Differs what={title} differs={mode !== 'inherit'} onReset={() => onMode('inherit')} />}
        >
            <ChoiceField
                label="Inherited or its own"
                choices={[
                    { value: 'inherit', label: `As in ${from}` },
                    { value: 'extend', label: `As in ${from}, and more` },
                    { value: 'override', label: 'Only what is set here' },
                ]}
                value={mode}
                onChange={onMode}
            />
            {mode === 'inherit' ? (
                shown
            ) : (
                <Disclosure header={<span className={small}>What {from} has</span>}>
                    {() => <div className={column}>{shown}</div>}
                </Disclosure>
            )}
            {mode !== 'inherit' && children}
        </Section>
    );
}
