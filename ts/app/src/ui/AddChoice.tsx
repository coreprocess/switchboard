import { makeStyles, Select } from '@fluentui/react-components';
import { useIsEditing } from './Editing.ts';
import type { Choice } from './fields.tsx';

const useStyles = makeStyles({ root: { maxWidth: '360px' } });

type Props = { label: string; choices: Choice<string>[]; onAdd: (value: string) => void; empty: string };

/** Adds one of some things to a list; it returns to its label after every choice. */
export function AddChoice({ label, choices, onAdd, empty }: Props) {
    const styles = useStyles();
    if (!useIsEditing()) {
        return null;
    }
    return (
        <Select
            className={styles.root}
            aria-label={label}
            value=""
            disabled={choices.length === 0}
            onChange={(event) => onAdd(event.target.value)}
        >
            <option value="" disabled>
                {choices.length === 0 ? empty : label}
            </option>
            {choices.map((choice) => (
                <option key={choice.value} value={choice.value}>
                    {choice.label}
                </option>
            ))}
        </Select>
    );
}
