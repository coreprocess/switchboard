import { Button, makeStyles, tokens } from '@fluentui/react-components';
import { useState } from 'react';
import { CopyButton } from './CopyButton.tsx';

/** Longer texts are shown on request: a tool's result can have a hundred thousand characters. */
const EXCERPT = 6_000;

const useStyles = makeStyles({
    root: { position: 'relative', minWidth: 0 },
    code: {
        margin: 0,
        padding: '10px 44px 10px 12px',
        maxHeight: '480px',
        overflow: 'auto',
        whiteSpace: 'pre-wrap',
        overflowWrap: 'anywhere',
        fontFamily: tokens.fontFamilyMonospace,
        fontSize: tokens.fontSizeBase200,
        lineHeight: tokens.lineHeightBase300,
        borderRadius: tokens.borderRadiusMedium,
        backgroundColor: tokens.colorNeutralBackground3,
    },
    copy: { position: 'absolute', top: '6px', right: '6px' },
});

export function CodeBlock({ text, label }: { text: string; label: string }) {
    const styles = useStyles();
    const [isComplete, setIsComplete] = useState(false);
    const isLong = text.length > EXCERPT && !isComplete;
    return (
        <div className={styles.root}>
            <pre className={styles.code} tabIndex={0} role="region" aria-label={label}>
                {isLong ? `${text.slice(0, EXCERPT)}…` : text}
            </pre>
            <div className={styles.copy}>
                <CopyButton text={text} label={`Copy: ${label.toLowerCase()}`} />
            </div>
            {isLong && (
                <Button size="small" appearance="transparent" onClick={() => setIsComplete(true)}>
                    Show all {text.length.toLocaleString('en-GB')} characters
                </Button>
            )}
        </div>
    );
}
