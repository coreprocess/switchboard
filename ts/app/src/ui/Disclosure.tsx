import { makeStyles, mergeClasses, tokens } from '@fluentui/react-components';
import { ChevronRightRegular } from '@fluentui/react-icons';
import { type ReactNode, useId, useState } from 'react';

const useStyles = makeStyles({
    root: {
        border: `1px solid ${tokens.colorNeutralStroke2}`,
        borderRadius: tokens.borderRadiusLarge,
        backgroundColor: tokens.colorNeutralBackground1,
        minWidth: 0,
    },
    header: {
        width: '100%',
        display: 'flex',
        alignItems: 'center',
        gap: '8px',
        padding: '6px 10px',
        border: 'none',
        borderRadius: tokens.borderRadiusLarge,
        background: 'none',
        font: 'inherit',
        color: 'inherit',
        textAlign: 'left',
        cursor: 'pointer',
        ':hover': { backgroundColor: tokens.colorSubtleBackgroundHover },
        ':focus-visible': { outline: `2px solid ${tokens.colorStrokeFocus2}`, outlineOffset: '-2px' },
    },
    chevron: { flexShrink: 0, color: tokens.colorNeutralForeground3, transition: 'transform 120ms' },
    open: { transform: 'rotate(90deg)' },
    body: { display: 'flex', flexDirection: 'column', gap: '10px', padding: '4px 12px 12px' },
});

type Props = {
    header: ReactNode;
    /** Built only when it is open: a conversation has thousands of these. */
    children: () => ReactNode;
    /** Whether it is open when it appears. */
    startsOpen?: boolean;
};

/** One line that opens into its details. */
export function Disclosure({ header, children, startsOpen = false }: Props) {
    const styles = useStyles();
    const [isOpen, setIsOpen] = useState(startsOpen);
    const bodyId = useId();
    return (
        <div className={styles.root}>
            <button
                type="button"
                className={styles.header}
                aria-expanded={isOpen}
                aria-controls={isOpen ? bodyId : undefined}
                onClick={() => setIsOpen(!isOpen)}
            >
                <ChevronRightRegular className={mergeClasses(styles.chevron, isOpen && styles.open)} />
                {header}
            </button>
            {isOpen && (
                <div id={bodyId} className={styles.body}>
                    {children()}
                </div>
            )}
        </div>
    );
}
