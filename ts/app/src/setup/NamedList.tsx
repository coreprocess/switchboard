import { makeStyles, tokens } from '@fluentui/react-components';
import { AddChoice } from '../ui/AddChoice.tsx';
import { useIsEditing } from '../ui/Editing.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { ItemCard } from '../ui/ItemCard.tsx';
import { TextLink } from '../ui/TextLink.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';

const useStyles = makeStyles({ name: { fontWeight: tokens.fontWeightSemibold } });

type Named = { id: string; name: string; description?: string | null };

export type IdListProps = {
    value: string[];
    onChange: (value: string[]) => void;
    /** What the agent has already from elsewhere, and is not offered again. */
    taken?: string[];
};

type Props = IdListProps & {
    all: { data: Named[] | undefined; error: unknown };
    linkTo: (id: string) => string;
    words: { add: string; noOther: string; none: string };
};

/** Things of the workspace an agent refers to by their IDs. */
export function NamedList({ value, onChange, taken = [], all, linkTo, words }: Props) {
    const styles = useStyles();
    const { small, quiet, flush } = useLayoutStyles();
    const isEditing = useIsEditing();
    const free = (all.data ?? []).filter(({ id }) => !value.includes(id) && !taken.includes(id));
    return (
        <>
            <ErrorMessage error={all.error} />
            {value.length === 0 && !isEditing && <p className={`${flush} ${quiet}`}>{words.none}</p>}
            {value.map((id) => {
                const thing = all.data?.find((one) => one.id === id);
                const name = thing?.name ?? id;
                return (
                    <ItemCard key={id} name={name} onRemove={() => onChange(value.filter((other) => other !== id))}>
                        <div>
                            <span className={styles.name}>
                                <TextLink to={linkTo(id)}>{name}</TextLink>
                            </span>
                            {thing?.description && <div className={small}>{thing.description}</div>}
                        </div>
                    </ItemCard>
                );
            })}
            <AddChoice
                label={words.add}
                empty={words.noOther}
                choices={free.map(({ id, name }) => ({ value: id, label: name }))}
                onAdd={(id) => onChange([...value, id])}
            />
        </>
    );
}
