import { makeStyles, tokens } from '@fluentui/react-components';
import type { ReactNode } from 'react';

const useStyles = makeStyles({
    list: { display: 'flex', flexDirection: 'column', gap: '14px', margin: 0 },
    term: { fontSize: tokens.fontSizeBase200, color: tokens.colorNeutralForeground2 },
    detail: { margin: '2px 0 0', overflowWrap: 'anywhere' },
});

type Fact = { label: string; value: ReactNode };

/** Names and values, one below the other. */
export function Facts({ facts }: { facts: (Fact | undefined)[] }) {
    const styles = useStyles();
    return (
        <dl className={styles.list}>
            {facts.map(
                (fact) =>
                    fact !== undefined && (
                        <div key={fact.label}>
                            <dt className={styles.term}>{fact.label}</dt>
                            <dd className={styles.detail}>{fact.value}</dd>
                        </div>
                    )
            )}
        </dl>
    );
}
