import { Button } from '@fluentui/react-components';
import { AddRegular } from '@fluentui/react-icons';
import { useIsEditing } from './Editing.ts';
import { TextField } from './fields.tsx';
import { ItemCard } from './ItemCard.tsx';
import { useLayoutStyles } from './useLayoutStyles.ts';

type Pairs = [string, string][];

/** Names and values a deploying project keeps with a definition. */
export function MetadataField({ value, onChange }: { value: Pairs; onChange: (value: Pairs) => void }) {
    const { column, row, grow, rowCentered, small } = useLayoutStyles();
    const isEditing = useIsEditing();
    const change = (index: number, pair: [string, string]) =>
        onChange(value.map((before, position) => (position === index ? pair : before)));
    return (
        <div className={column}>
            {value.length === 0 && !isEditing && <span className={small}>None</span>}
            {value.map(([name, text], index) => (
                // pairs have no identity but their place
                <ItemCard
                    key={index}
                    name={name || 'this entry'}
                    onRemove={() => onChange(value.filter((_, position) => position !== index))}
                >
                    <div className={row}>
                        <TextField
                            className={grow}
                            label="Name"
                            value={name}
                            onChange={(next) => change(index, [next, text])}
                        />
                        <TextField
                            className={grow}
                            label="Value"
                            value={text}
                            onChange={(next) => change(index, [name, next])}
                        />
                    </div>
                </ItemCard>
            ))}
            {isEditing && (
                <div className={rowCentered}>
                    <Button icon={<AddRegular />} onClick={() => onChange([...value, ['', '']])}>
                        Add entry
                    </Button>
                </div>
            )}
        </div>
    );
}
