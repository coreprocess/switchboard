import { makeStyles, Subtitle2, tokens } from '@fluentui/react-components';
import type { ReactNode } from 'react';

const useStyles = makeStyles({
    section: {
        display: 'flex',
        flexDirection: 'column',
        gap: '12px',
        padding: '16px 20px 20px',
        border: `1px solid ${tokens.colorNeutralStroke2}`,
        borderRadius: tokens.borderRadiusXLarge,
        backgroundColor: tokens.colorNeutralBackground1,
        minWidth: 0,
    },
    header: { display: 'flex', alignItems: 'center', gap: '12px', justifyContent: 'space-between', flexWrap: 'wrap' },
    title: { margin: 0 },
    about: { margin: 0, color: tokens.colorNeutralForeground2, maxWidth: '80ch' },
});

type Props = { title: string; about?: ReactNode; actions?: ReactNode; children?: ReactNode };

export function Section({ title, about, actions, children }: Props) {
    const styles = useStyles();
    return (
        <section className={styles.section} aria-label={title}>
            <div className={styles.header}>
                <Subtitle2 as="h2" className={styles.title}>
                    {title}
                </Subtitle2>
                {actions}
            </div>
            {about !== undefined && <p className={styles.about}>{about}</p>}
            {children}
        </section>
    );
}
