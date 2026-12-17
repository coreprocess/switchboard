import { makeStyles, tokens } from '@fluentui/react-components';
import type { ReactNode } from 'react';
import { Link } from 'react-router';

const useStyles = makeStyles({
    link: {
        color: tokens.colorBrandForegroundLink,
        textDecorationLine: 'underline',
        textUnderlineOffset: '2px',
        ':focus-visible': {
            outline: `2px solid ${tokens.colorStrokeFocus2}`,
            borderRadius: tokens.borderRadiusSmall,
        },
    },
});

export function TextLink({ to, children }: { to: string; children: ReactNode }) {
    const styles = useStyles();
    return (
        <Link to={to} className={styles.link}>
            {children}
        </Link>
    );
}
