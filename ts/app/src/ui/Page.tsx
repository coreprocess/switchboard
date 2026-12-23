import { Breadcrumb, BreadcrumbDivider, BreadcrumbItem, makeStyles, Title2, tokens } from '@fluentui/react-components';
import type { ReactNode } from 'react';
import { TextLink } from './TextLink.tsx';

const useStyles = makeStyles({
    page: {
        display: 'flex',
        flexDirection: 'column',
        gap: '20px',
        padding: '24px 32px 48px',
        maxWidth: '1280px',
        boxSizing: 'border-box',
        '@media (max-width: 640px)': { padding: '16px 16px 32px' },
    },
    header: { display: 'flex', flexWrap: 'wrap', gap: '12px', alignItems: 'flex-start' },
    titles: { flex: '1 1 300px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: '4px' },
    title: { overflowWrap: 'anywhere', margin: 0 },
    about: { color: tokens.colorNeutralForeground2 },
    actions: { display: 'flex', flexWrap: 'wrap', gap: '8px', alignItems: 'center' },
});

/** A list, as the way back from a page of one of its things. */
export type Parent = { label: string; to: string };

type Props = {
    title: string;
    about?: ReactNode;
    /** The list this page belongs to. */
    parent?: Parent;
    actions?: ReactNode;
    children: ReactNode;
};

export function Page({ title, about, parent, actions, children }: Props) {
    const styles = useStyles();
    return (
        <div className={styles.page}>
            <title>{`${title} – Switchboard`}</title>
            <header className={styles.header}>
                <div className={styles.titles}>
                    {parent !== undefined && (
                        <Breadcrumb size="small" aria-label="Where you are">
                            <BreadcrumbItem>
                                <TextLink to={parent.to}>{parent.label}</TextLink>
                            </BreadcrumbItem>
                            <BreadcrumbDivider />
                        </Breadcrumb>
                    )}
                    <Title2 as="h1" className={styles.title}>
                        {title}
                    </Title2>
                    {about !== undefined && <div className={styles.about}>{about}</div>}
                </div>
                <div className={styles.actions}>{actions}</div>
            </header>
            {children}
        </div>
    );
}
