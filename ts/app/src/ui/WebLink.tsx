import { makeStyles, tokens } from '@fluentui/react-components';
import type { ReactNode } from 'react';
import { webAddress } from './webAddress.ts';

const useStyles = makeStyles({
    link: {
        color: tokens.colorBrandForegroundLink,
        textDecorationLine: 'underline',
        textUnderlineOffset: '2px',
    },
});

/** Leads out of the app, in a new tab. Without an address of the web it is only text. */
export function WebLink({ to, children }: { to: string | null | undefined; children: ReactNode }) {
    const styles = useStyles();
    const address = webAddress(to);
    return address === undefined ? (
        <>{children}</>
    ) : (
        <a className={styles.link} href={address} target="_blank" rel="noopener noreferrer">
            {children}
        </a>
    );
}
