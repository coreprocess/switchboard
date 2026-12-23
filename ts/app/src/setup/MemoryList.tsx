import { makeStyles, mergeClasses, tokens } from '@fluentui/react-components';
import { useQuery } from '@tanstack/react-query';
import type { MemoryAccess, MemoryRef } from '@this/switchboard-api/types.ts';
import { memoryStoresQuery } from '../queries.ts';
import { useSpace } from '../spaces/SpaceContext.ts';
import { AddChoice } from '../ui/AddChoice.tsx';
import { useIsEditing } from '../ui/Editing.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { AreaField, type Choice, ChoiceField } from '../ui/fields.tsx';
import { ItemCard } from '../ui/ItemCard.tsx';
import { TextLink } from '../ui/TextLink.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';

const ACCESS: Choice<MemoryAccess>[] = [
    { value: 'read_write', label: 'Read and write' },
    { value: 'read_only', label: 'Read only' },
];

const useStyles = makeStyles({ name: { fontWeight: tokens.fontWeightSemibold } });

type Props = { value: MemoryRef[]; onChange: (value: MemoryRef[]) => void };

/** The memory stores an agent works with, and how. */
export function MemoryList({ value, onChange }: Props) {
    const styles = useStyles();
    const { row, grow, quiet, flush } = useLayoutStyles();
    const isEditing = useIsEditing();
    const stores = useQuery(memoryStoresQuery(useSpace().id));
    const free = (stores.data ?? []).filter(({ id }) => !value.some(({ memory_store_id }) => memory_store_id === id));
    const replace = (before: MemoryRef, after: MemoryRef) =>
        onChange(value.map((memory) => (memory === before ? after : memory)));

    return (
        <>
            <ErrorMessage error={stores.error} />
            {value.length === 0 && !isEditing && <p className={mergeClasses(flush, quiet)}>No memory</p>}
            {value.map((memory) => {
                const { memory_store_id: id, access = 'read_write', instructions } = memory;
                const name = stores.data?.find((store) => store.id === id)?.name ?? id;
                return (
                    <ItemCard key={id} name={name} onRemove={() => onChange(value.filter((other) => other !== memory))}>
                        <div className={row}>
                            <span className={mergeClasses(grow, styles.name)}>
                                <TextLink to={`/memory/${id}`}>{name}</TextLink>
                            </span>
                            <ChoiceField
                                label="Access"
                                choices={ACCESS}
                                value={access}
                                onChange={(next) => replace(memory, { ...memory, access: next })}
                            />
                        </div>
                        {(isEditing || instructions) && (
                            <AreaField
                                label="Instructions"
                                rows={2}
                                hint="What the agent is told about this store."
                                value={instructions ?? ''}
                                onChange={(text) => replace(memory, { ...memory, instructions: text || undefined })}
                            />
                        )}
                    </ItemCard>
                );
            })}
            <AddChoice
                label="Add a memory store"
                empty="No other memory stores"
                choices={free.map(({ id, name }) => ({ value: id, label: name }))}
                onAdd={(id) => onChange([...value, { memory_store_id: id, access: 'read_write' }])}
            />
        </>
    );
}
