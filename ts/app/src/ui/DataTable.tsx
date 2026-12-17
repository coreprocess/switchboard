import {
    makeStyles,
    mergeClasses,
    Table,
    TableBody,
    TableCell,
    TableHeader,
    TableHeaderCell,
    TableRow,
    tokens,
} from '@fluentui/react-components';
import type { ReactNode } from 'react';
import { Link } from 'react-router';

const useStyles = makeStyles({
    frame: {
        overflowX: 'auto',
        border: `1px solid ${tokens.colorNeutralStroke2}`,
        borderRadius: tokens.borderRadiusXLarge,
        backgroundColor: tokens.colorNeutralBackground1,
    },
    table: { tableLayout: 'auto', minWidth: '640px' },
    headerCell: { fontWeight: tokens.fontWeightSemibold },
    cell: { paddingTop: '10px', paddingBottom: '10px', height: 'auto', overflowWrap: 'break-word' },
    end: { textAlign: 'right', whiteSpace: 'nowrap', '& > *': { justifyContent: 'flex-end' } },
    linkedRow: { position: 'relative' },
    // the link of the first column covers the row, so the row can be clicked and the keyboard still finds one link
    link: {
        color: tokens.colorBrandForegroundLink,
        fontWeight: tokens.fontWeightSemibold,
        textDecorationLine: 'none',
        '::after': { content: '""', position: 'absolute', inset: 0 },
        ':hover': { textDecorationLine: 'underline' },
        ':focus-visible': { outlineStyle: 'none' },
        ':focus-visible::after': { outline: `2px solid ${tokens.colorStrokeFocus2}`, outlineOffset: '-2px' },
    },
    // controls in a linked row stay above the link
    above: { position: 'relative', zIndex: 1 },
});

export type Column<Row> = {
    label: string;
    render: (row: Row) => ReactNode;
    /** Numbers stand at the end of their column. */
    isNumber?: boolean;
    /** The cell holds controls of its own. */
    hasControls?: boolean;
};

type Props<Row> = {
    label: string;
    rows: Row[];
    columns: Column<Row>[];
    rowKey: (row: Row) => string;
    /** Where a click on the row leads. */
    rowLink?: (row: Row) => string;
};

export function DataTable<Row>({ label, rows, columns, rowKey, rowLink }: Props<Row>) {
    const styles = useStyles();
    return (
        // a wide table scrolls by itself; the keyboard has to reach it for that
        <div className={styles.frame} tabIndex={0} role="region" aria-label={label}>
            <Table className={styles.table} aria-label={label}>
                <TableHeader>
                    <TableRow>
                        {columns.map((column) => (
                            <TableHeaderCell
                                key={column.label}
                                className={mergeClasses(styles.headerCell, column.isNumber && styles.end)}
                            >
                                {column.label}
                            </TableHeaderCell>
                        ))}
                    </TableRow>
                </TableHeader>
                <TableBody>
                    {rows.map((row) => (
                        <TableRow key={rowKey(row)} className={rowLink && styles.linkedRow}>
                            {columns.map((column, index) => (
                                <TableCell
                                    key={column.label}
                                    className={mergeClasses(styles.cell, column.isNumber && styles.end)}
                                >
                                    {index === 0 && rowLink !== undefined ? (
                                        <Link to={rowLink(row)} className={styles.link}>
                                            {column.render(row)}
                                        </Link>
                                    ) : (
                                        <div className={column.hasControls ? styles.above : undefined}>
                                            {column.render(row)}
                                        </div>
                                    )}
                                </TableCell>
                            ))}
                        </TableRow>
                    ))}
                </TableBody>
            </Table>
        </div>
    );
}
