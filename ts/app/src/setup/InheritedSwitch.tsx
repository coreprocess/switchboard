import type { Choice } from '../ui/fields.tsx';
import { InheritedChoice } from '../ui/InheritedChoice.tsx';

const CHOICES: Choice<'yes' | 'no'>[] = [
    { value: 'yes', label: 'Yes' },
    { value: 'no', label: 'No' },
];

type Props = {
    label: string;
    hint: string;
    inherited: boolean;
    /** Where it is inherited from, in words. */
    from: string;
    value: boolean | undefined;
    onChange: (value: boolean | undefined) => void;
    className?: string;
};

/** Yes, no, or as it is inherited. */
export function InheritedSwitch({ inherited, from, value, onChange, ...rest }: Props) {
    return (
        <InheritedChoice
            {...rest}
            inherited={`${inherited ? 'Yes' : 'No'} – from ${from}`}
            choices={CHOICES}
            value={value === undefined ? undefined : value ? 'yes' : 'no'}
            onChange={(chosen) => onChange(chosen === undefined ? undefined : chosen === 'yes')}
        />
    );
}
