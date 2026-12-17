import { makeStyles, tokens } from '@fluentui/react-components';
import type { ReactNode } from 'react';

const useStyles = makeStyles({
    note: {
        padding: '40px 24px',
        textAlign: 'center',
        color: tokens.colorNeutralForeground2,
        border: `1px dashed ${tokens.colorNeutralStroke1}`,
        borderRadius: tokens.borderRadiusXLarge,
    },
});

/** Says in place of a list that there is nothing in it. */
export function EmptyNote({ children }: { children: ReactNode }) {
    return <div className={useStyles().note}>{children}</div>;
}
