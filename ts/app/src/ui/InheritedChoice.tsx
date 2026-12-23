import { type Choice, ChoiceField } from './fields.tsx';

/** What the first choice stands for; no other choice has this value. */
const INHERITED = '';

type Props<T extends string> = {
    label: string;
    /** What counts while nothing is chosen, in words. */
    inherited: string;
    choices: Choice<T>[];
    value: T | undefined;
    onChange: (value: T | undefined) => void;
    hint?: string;
    className?: string;
};

/** Chooses something, or leaves it as it is inherited. */
export function InheritedChoice<T extends string>({ inherited, choices, value, onChange, ...rest }: Props<T>) {
    return (
        <ChoiceField<T | typeof INHERITED>
            {...rest}
            choices={[{ value: INHERITED, label: inherited }, ...choices]}
            value={value ?? INHERITED}
            onChange={(chosen) => onChange(chosen === INHERITED ? undefined : chosen)}
        />
    );
}
