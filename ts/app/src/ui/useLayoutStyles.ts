import { makeStyles, tokens } from '@fluentui/react-components';

/** Arrangements that many pages share. */
export const useLayoutStyles = makeStyles({
    column: { display: 'flex', flexDirection: 'column', gap: '12px', minWidth: 0 },
    /** Wraps to a new line when the window is narrow. */
    row: { display: 'flex', flexWrap: 'wrap', gap: '12px', alignItems: 'flex-start' },
    rowCentered: { display: 'flex', flexWrap: 'wrap', gap: '4px 12px', alignItems: 'center' },
    /** A part of a row that takes its share of the width. */
    grow: { flex: '1 1 240px', minWidth: 0 },
    quiet: { color: tokens.colorNeutralForeground2 },
    small: { fontSize: tokens.fontSizeBase200, color: tokens.colorNeutralForeground2 },
    flush: { margin: 0 },
});
