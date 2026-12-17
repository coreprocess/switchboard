import { makeStyles, mergeClasses, tokens } from '@fluentui/react-components';
import { useMemo } from 'react';
import { type DiffLine, diffParts } from './diff.ts';

const useStyles = makeStyles({
    frame: {
        margin: 0,
        overflowX: 'auto',
        maxHeight: '60vh',
        border: `1px solid ${tokens.colorNeutralStroke2}`,
        borderRadius: tokens.borderRadiusMedium,
        fontFamily: tokens.fontFamilyMonospace,
        fontSize: tokens.fontSizeBase200,
        lineHeight: tokens.lineHeightBase300,
        backgroundColor: tokens.colorNeutralBackground1,
    },
    line: {
        display: 'grid',
        gridTemplateColumns: '24px 1fr',
        whiteSpace: 'pre-wrap',
        overflowWrap: 'anywhere',
        minHeight: tokens.lineHeightBase300,
    },
    mark: { textAlign: 'center', userSelect: 'none' },
    added: { backgroundColor: tokens.colorPaletteGreenBackground1, color: tokens.colorNeutralForeground1 },
    removed: { backgroundColor: tokens.colorPaletteRedBackground1, color: tokens.colorNeutralForeground1 },
    skipped: {
        padding: '2px 24px',
        color: tokens.colorNeutralForeground2,
        backgroundColor: tokens.colorNeutralBackground3,
    },
    none: { margin: 0, color: tokens.colorNeutralForeground2 },
});

const MARKS = { same: ' ', added: '+', removed: '−' };
const SPOKEN = { same: '', added: 'added: ', removed: 'removed: ' };
const hidden = { position: 'absolute', width: 1, height: 1, overflow: 'hidden', clipPath: 'inset(50%)' } as const;

function Line({ line }: { line: DiffLine }) {
    const styles = useStyles();
    return (
        <div className={mergeClasses(styles.line, line.kind !== 'same' && styles[line.kind])}>
            <span className={styles.mark} aria-hidden>
                {MARKS[line.kind]}
            </span>
            <span>
                {line.kind !== 'same' && <span style={hidden}>{SPOKEN[line.kind]}</span>}
                {line.text}
            </span>
        </div>
    );
}

/** What changed between two texts, line by line. */
export function DiffView({ before, after }: { before: string; after: string }) {
    const styles = useStyles();
    const parts = useMemo(() => diffParts(before, after), [before, after]);
    if (parts.length === 0) {
        return <p className={styles.none}>No differences.</p>;
    }
    return (
        <div className={styles.frame} tabIndex={0} role="region" aria-label="Differences">
            {parts.map((part, index) =>
                part.kind === 'skipped' ? (
                    <div key={index} className={styles.skipped}>
                        {part.count} unchanged {part.count === 1 ? 'line' : 'lines'}
                    </div>
                ) : (
                    part.lines.map((line, lineIndex) => <Line key={`${index}-${lineIndex}`} line={line} />)
                )
            )}
        </div>
    );
}
