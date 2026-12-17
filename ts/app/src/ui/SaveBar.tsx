import { Button, makeStyles, tokens } from '@fluentui/react-components';
import type { ReactNode } from 'react';

const useStyles = makeStyles({
    bar: {
        position: 'sticky',
        bottom: '0',
        zIndex: 2,
        display: 'flex',
        flexDirection: 'column',
        gap: '12px',
        padding: '12px 0',
        backgroundColor: tokens.colorNeutralBackground2,
        borderTop: `1px solid ${tokens.colorNeutralStroke2}`,
    },
    buttons: { display: 'flex', gap: '8px', alignItems: 'center', flexWrap: 'wrap' },
    state: { color: tokens.colorNeutralForeground2 },
});

type Props = {
    isDirty: boolean;
    isPending: boolean;
    /** What has to be corrected before anything can be saved. */
    problem?: string;
    saveLabel: string;
    onSave: () => void;
    /** Absent for something new: there is nothing to go back to. */
    onDiscard?: () => void;
    /** Errors and warnings about what is being saved. */
    children?: ReactNode;
};

/** Stays at the lower edge of a form, so that saving is always in reach. */
export function SaveBar({ isDirty, isPending, problem, saveLabel, onSave, onDiscard, children }: Props) {
    const styles = useStyles();
    return (
        <div className={styles.bar}>
            {children}
            <div className={styles.buttons}>
                <Button appearance="primary" disabled={!isDirty || isPending || problem !== undefined} onClick={onSave}>
                    {saveLabel}
                </Button>
                {onDiscard !== undefined && (
                    <Button disabled={!isDirty || isPending} onClick={onDiscard}>
                        Discard changes
                    </Button>
                )}
                <span className={styles.state}>{problem ?? (isDirty ? 'Not saved yet' : 'No changes')}</span>
            </div>
        </div>
    );
}
