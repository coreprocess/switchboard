import { Button, makeStyles, tokens } from '@fluentui/react-components';
import { DeleteRegular } from '@fluentui/react-icons';
import type { ReactNode } from 'react';
import { useIsEditing } from './Editing.ts';

const useStyles = makeStyles({
    card: {
        display: 'flex',
        gap: '12px',
        alignItems: 'flex-start',
        padding: '12px',
        borderRadius: tokens.borderRadiusLarge,
        backgroundColor: tokens.colorNeutralBackground2,
    },
    content: { flex: 1, minWidth: 0, display: 'flex', flexDirection: 'column', gap: '12px' },
});

type Props = { name: string; onRemove: () => void; children: ReactNode };

/** One entry of a list inside a form. */
export function ItemCard({ name, onRemove, children }: Props) {
    const styles = useStyles();
    const isEditing = useIsEditing();
    return (
        <div className={styles.card}>
            <div className={styles.content}>{children}</div>
            {isEditing && (
                <Button
                    appearance="subtle"
                    icon={<DeleteRegular />}
                    aria-label={`Remove ${name}`}
                    title={`Remove ${name}`}
                    onClick={onRemove}
                />
            )}
        </div>
    );
}
