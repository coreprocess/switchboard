import { Button, makeStyles, mergeClasses, tokens } from '@fluentui/react-components';
import { AttachRegular } from '@fluentui/react-icons';
import { useMutation, useQuery } from '@tanstack/react-query';
import type { MemoryAccess, Resource } from '@this/switchboard-api/types.ts';
import { useRef } from 'react';
import { uploadFile } from '../api.ts';
import { memoryStoresQuery } from '../queries.ts';
import { useSpace } from '../spaces/SpaceContext.ts';
import { AddChoice } from '../ui/AddChoice.tsx';
import { useIsEditing } from '../ui/Editing.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { AreaField, type Choice, ChoiceField, TextField } from '../ui/fields.tsx';
import { ItemCard } from '../ui/ItemCard.tsx';
import { Section } from '../ui/Section.tsx';
import { TextLink } from '../ui/TextLink.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';

const ACCESS: Choice<MemoryAccess>[] = [
    { value: 'read_write', label: 'Read and write' },
    { value: 'read_only', label: 'Read only' },
];

const useStyles = makeStyles({
    name: { fontWeight: tokens.fontWeightSemibold },
    input: { display: 'none' },
});

function AddFile({ onAdd }: { onAdd: (resource: Resource) => void }) {
    const styles = useStyles();
    const input = useRef<HTMLInputElement>(null);
    const upload = useMutation({
        mutationFn: async (file: File): Promise<Resource> => ({
            type: 'file',
            file_id: await uploadFile(file),
            mount_path: file.name,
        }),
        onSuccess: onAdd,
    });
    return (
        <>
            <Button icon={<AttachRegular />} disabled={upload.isPending} onClick={() => input.current?.click()}>
                Add a file
            </Button>
            <input
                ref={input}
                className={styles.input}
                type="file"
                aria-label="File for the sandbox"
                onChange={(event) => {
                    const file = event.target.files?.[0];
                    if (file !== undefined) {
                        upload.mutate(file);
                    }
                    event.target.value = '';
                }}
            />
            <ErrorMessage error={upload.error} />
        </>
    );
}

type Props = { value: Resource[]; onChange: (value: Resource[]) => void };

/** The memory stores and files every session finds in its sandbox. */
export function DeploymentResources({ value, onChange }: Props) {
    const styles = useStyles();
    const { row, grow, rowCentered } = useLayoutStyles();
    const isEditing = useIsEditing();
    const stores = useQuery(memoryStoresQuery(useSpace().id, true));
    const isUsed = (id: string) =>
        value.some((resource) => resource.type === 'memory_store' && resource.memory_store_id === id);
    const free = (stores.data ?? []).filter(({ id, archived_at }) => !archived_at && !isUsed(id));
    const replace = (before: Resource, after: Resource) =>
        onChange(value.map((resource) => (resource === before ? after : resource)));
    const remove = (gone: Resource) => onChange(value.filter((resource) => resource !== gone));

    return (
        <Section title="Memory and files" about="What every session finds in its sandbox.">
            <ErrorMessage error={stores.error} />
            {value.map((resource) => {
                if (resource.type === 'file') {
                    const name = resource.mount_path ?? resource.file_id;
                    return (
                        <ItemCard key={resource.file_id} name={name} onRemove={() => remove(resource)}>
                            <TextField
                                label="File, below /mnt/session/uploads"
                                value={resource.mount_path ?? ''}
                                onChange={(path) => replace(resource, { ...resource, mount_path: path || null })}
                            />
                        </ItemCard>
                    );
                }
                const { memory_store_id: id, access = 'read_write', instructions } = resource;
                const name = stores.data?.find((store) => store.id === id)?.name ?? id;
                return (
                    <ItemCard key={id} name={name} onRemove={() => remove(resource)}>
                        <div className={row}>
                            <span className={mergeClasses(grow, styles.name)}>
                                <TextLink to={`/memory/${id}`}>{name}</TextLink>
                            </span>
                            <ChoiceField
                                label="Access"
                                choices={ACCESS}
                                value={access}
                                onChange={(next) => replace(resource, { ...resource, access: next })}
                            />
                        </div>
                        <AreaField
                            label="Instructions"
                            rows={2}
                            hint="What the agent is told about this store."
                            value={instructions ?? ''}
                            onChange={(text) => replace(resource, { ...resource, instructions: text || null })}
                        />
                    </ItemCard>
                );
            })}
            {isEditing && (
                <div className={rowCentered}>
                    <AddChoice
                        label="Add a memory store"
                        empty="No other memory stores"
                        choices={free.map(({ id, name }) => ({ value: id, label: name }))}
                        onAdd={(id) =>
                            onChange([...value, { type: 'memory_store', memory_store_id: id, access: 'read_write' }])
                        }
                    />
                    <AddFile onAdd={(resource) => onChange([...value, resource])} />
                </div>
            )}
        </Section>
    );
}
