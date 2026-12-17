import { makeStyles, SearchBox, Switch } from '@fluentui/react-components';
import { type ReactNode, useState } from 'react';
import { type Column, DataTable } from './DataTable.tsx';
import { EmptyNote } from './EmptyNote.tsx';
import { Loaded } from './Loaded.tsx';
import { Page } from './Page.tsx';

const useStyles = makeStyles({
    filters: { display: 'flex', flexWrap: 'wrap', gap: '8px 20px', alignItems: 'center' },
    search: { width: '280px', maxWidth: '100%' },
});

type Props<Row> = {
    title: string;
    about: string;
    actions?: ReactNode;
    notice?: ReactNode;
    query: { data: Row[] | undefined; error: unknown; refetch: () => unknown };
    columns: Column<Row>[];
    rowKey: (row: Row) => string;
    rowLink?: (row: Row) => string;
    /** What the search looks at. */
    rowText: (row: Row) => string;
    empty: string;
    archived?: { isShown: boolean; onChange: (isShown: boolean) => void };
};

/** A page with everything of one kind. */
export function ListPage<Row>(props: Props<Row>) {
    const { title, about, actions, notice, query, columns, rowKey, rowLink, rowText, empty, archived } = props;
    const styles = useStyles();
    const [search, setSearch] = useState('');
    const wanted = search.trim().toLowerCase();

    return (
        <Page title={title} about={about} actions={actions}>
            {notice}
            <div className={styles.filters}>
                <SearchBox
                    className={styles.search}
                    placeholder="Search"
                    aria-label={`Search in ${title.toLowerCase()}`}
                    value={search}
                    onChange={(_, data) => setSearch(data.value)}
                />
                {archived !== undefined && (
                    <Switch
                        label="Show archived"
                        checked={archived.isShown}
                        onChange={(_, data) => archived.onChange(data.checked)}
                    />
                )}
            </div>
            <Loaded query={query}>
                {(all) => {
                    const rows = all.filter((row) => rowText(row).toLowerCase().includes(wanted));
                    if (rows.length === 0) {
                        return <EmptyNote>{all.length === 0 ? empty : 'Nothing matches.'}</EmptyNote>;
                    }
                    return <DataTable label={title} rows={rows} columns={columns} rowKey={rowKey} rowLink={rowLink} />;
                }}
            </Loaded>
        </Page>
    );
}
