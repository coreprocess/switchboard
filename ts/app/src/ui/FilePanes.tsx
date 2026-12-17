import { makeStyles, mergeClasses, tokens } from '@fluentui/react-components';
import type { ReactNode } from 'react';

const useStyles = makeStyles({
    panes: {
        display: 'grid',
        gridTemplateColumns: 'minmax(200px, 280px) minmax(0, 1fr)',
        gap: '16px',
        alignItems: 'start',
        '@media (max-width: 800px)': { gridTemplateColumns: 'minmax(0, 1fr)' },
    },
    pane: {
        minWidth: 0,
        padding: '12px',
        border: `1px solid ${tokens.colorNeutralStroke2}`,
        borderRadius: tokens.borderRadiusXLarge,
        backgroundColor: tokens.colorNeutralBackground1,
    },
    content: { display: 'flex', flexDirection: 'column', gap: '12px', padding: '16px 20px' },
});

/** Files on the left, the chosen one on the right. */
export function FilePanes({ files, children }: { files: ReactNode; children: ReactNode }) {
    const styles = useStyles();
    return (
        <div className={styles.panes}>
            <div className={styles.pane}>{files}</div>
            <div className={mergeClasses(styles.pane, styles.content)}>{children}</div>
        </div>
    );
}
