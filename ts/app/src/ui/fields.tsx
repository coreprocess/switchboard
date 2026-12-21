// The form fields of the app. Inside an `EditingContext` that says no they only show their value.

import { Field, Input, makeStyles, mergeClasses, Select, Switch, Textarea, tokens } from '@fluentui/react-components';
import { useIsEditing } from './Editing.ts';

const useStyles = makeStyles({
    monospace: { '& textarea, & input': { fontFamily: tokens.fontFamilyMonospace, fontSize: tokens.fontSizeBase200 } },
    // a long choice must not make the field wider than its place
    select: { minWidth: 0, gridTemplateColumns: 'minmax(0, 1fr)' },
    // the component limits its height, which leaves nothing to drag
    area: { '& textarea': { maxHeight: 'none' } },
});

type Common<T> = {
    label: string;
    value: T;
    onChange: (value: T) => void;
    hint?: string;
    /** What is wrong with the value. */
    problem?: string;
    isRequired?: boolean;
    className?: string;
};

type TextProps = Common<string> & {
    type?: 'text' | 'url' | 'password' | 'number';
    placeholder?: string;
    isMonospace?: boolean;
    contentBefore?: string;
};

export function TextField(props: TextProps) {
    const { label, value, onChange, hint, problem, isRequired, className, contentBefore } = props;
    const isEditing = useIsEditing();
    const styles = useStyles();
    return (
        <Field
            label={label}
            hint={isEditing ? hint : undefined}
            validationMessage={problem}
            required={isRequired && isEditing}
            className={className}
        >
            <Input
                className={props.isMonospace ? styles.monospace : undefined}
                type={props.type}
                placeholder={props.placeholder}
                autoComplete="off"
                step="any"
                contentBefore={contentBefore}
                readOnly={!isEditing}
                appearance={isEditing ? 'outline' : 'filled-darker'}
                value={value}
                onChange={(_, data) => onChange(data.value)}
            />
        </Field>
    );
}

type AreaProps = Common<string> & { rows?: number; placeholder?: string; isMonospace?: boolean };

export function AreaField(props: AreaProps) {
    const { label, value, onChange, hint, problem, isRequired, className, rows = 3, placeholder, isMonospace } = props;
    const isEditing = useIsEditing();
    const styles = useStyles();
    return (
        <Field
            label={label}
            hint={isEditing ? hint : undefined}
            validationMessage={problem}
            required={isRequired && isEditing}
            className={className}
        >
            <Textarea
                className={mergeClasses(styles.area, isMonospace && styles.monospace)}
                resize="vertical"
                placeholder={placeholder}
                readOnly={!isEditing}
                appearance={isEditing ? 'outline' : 'filled-darker'}
                textarea={{ rows, spellCheck: !isMonospace }}
                value={value}
                onChange={(_, data) => onChange(data.value)}
            />
        </Field>
    );
}

type LinesProps = Omit<AreaProps, 'value' | 'onChange'> & { value: string[]; onChange: (value: string[]) => void };

/** A list of short texts, one per line. Empty lines stay while the person types; `cleanLines` drops them. */
export function LinesField({ value, onChange, ...rest }: LinesProps) {
    return <AreaField {...rest} isMonospace value={value.join('\n')} onChange={(text) => onChange(text.split('\n'))} />;
}

export function cleanLines(lines: string[]): string[] {
    return lines.map((line) => line.trim()).filter((line) => line !== '');
}

export type Choice<T extends string> = { value: T; label: string };

type ChoiceProps<T extends string> = Common<T> & {
    choices: Choice<T>[];
    /** Shown while nothing is chosen. */
    placeholder?: string;
};

export function ChoiceField<T extends string>(props: ChoiceProps<T>) {
    const { label, value, onChange, hint, problem, isRequired, className, choices, placeholder } = props;
    const isEditing = useIsEditing();
    const styles = useStyles();
    if (!isEditing) {
        const chosen = choices.find((choice) => choice.value === value);
        return (
            <Field label={label} className={className}>
                <Input appearance="filled-darker" readOnly value={chosen?.label ?? value} />
            </Field>
        );
    }
    return (
        <Field label={label} hint={hint} validationMessage={problem} required={isRequired} className={className}>
            <Select
                className={styles.select}
                value={value}
                onChange={(event) => {
                    const chosen = choices.find((choice) => choice.value === event.target.value);
                    if (chosen !== undefined) {
                        onChange(chosen.value);
                    }
                }}
            >
                {placeholder !== undefined && (
                    <option value="" disabled>
                        {placeholder}
                    </option>
                )}
                {choices.map((choice) => (
                    <option key={choice.value} value={choice.value}>
                        {choice.label}
                    </option>
                ))}
            </Select>
        </Field>
    );
}

type SwitchProps = {
    label: string;
    value: boolean;
    onChange: (value: boolean) => void;
    hint?: string;
    /** Shown, but not for this person to change. */
    isDisabled?: boolean;
};

export function SwitchField({ label, value, onChange, hint, isDisabled }: SwitchProps) {
    const isEditing = useIsEditing();
    const field = (
        <Switch
            label={label}
            disabled={!isEditing || isDisabled}
            checked={value}
            onChange={(_, data) => onChange(data.checked)}
        />
    );
    return hint === undefined ? field : <Field hint={hint}>{field}</Field>;
}
