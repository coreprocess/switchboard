import { Button } from '@fluentui/react-components';
import { EditRegular } from '@fluentui/react-icons';
import { useQuery } from '@tanstack/react-query';
import type { ModelView } from '@this/switchboard-api/types.ts';
import { type ReactNode, useState } from 'react';
import { modelsQuery } from '../queries.ts';
import { useIsAdmin } from '../signin/SignInContext.ts';
import type { Column } from '../ui/DataTable.tsx';
import { formatCompact, formatCount, formatUsd } from '../ui/format.ts';
import { ListPage } from '../ui/ListPage.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { NoteDialog } from './NoteDialog.tsx';
import { ProcessingBadge } from './ProcessingBadge.tsx';
import { PROVIDERS } from './words.ts';

function Prices({ price }: { price: ModelView['price'] }) {
    const { small } = useLayoutStyles();
    if (!price) {
        return <>Unknown</>;
    }
    return (
        <>
            {formatUsd(price.input)} / {formatUsd(price.output)}
            <div className={small}>
                cache: {formatUsd(price.cached_input)} read, {formatUsd(price.cache_write)} write
            </div>
        </>
    );
}

function WithDetail({ detail, children }: { detail: string; children: ReactNode }) {
    const { small } = useLayoutStyles();
    return (
        <>
            {children}
            <div className={small}>{detail}</div>
        </>
    );
}

const COLUMNS: Column<ModelView>[] = [
    {
        label: 'Name',
        render: ({ id, provider, model, version }) => (
            <WithDetail detail={`${PROVIDERS[provider]} ${model}${version && `, version ${version}`}`}>
                <strong>{id}</strong>
            </WithDetail>
        ),
    },
    { label: 'League', isNumber: true, render: ({ league }) => league ?? '–' },
    { label: 'Strengths', render: ({ strengths }) => strengths ?? '–' },
    {
        label: 'Context',
        isNumber: true,
        render: ({ context_window }) => (
            <span title={formatCount(context_window)}>{formatCompact(context_window)}</span>
        ),
    },
    { label: 'In / out per million tokens', isNumber: true, render: ({ price }) => <Prices price={price} /> },
    {
        label: 'Processing',
        render: ({ processing, resource }) => (
            <WithDetail detail={`Resource ${resource}`}>
                <ProcessingBadge processing={processing} />
            </WithDetail>
        ),
    },
];

export function ModelsPage() {
    const isAdmin = useIsAdmin();
    const [edited, setEdited] = useState<ModelView>();
    const editing: Column<ModelView> = {
        label: 'Note',
        hasControls: true,
        render: (model) => (
            <Button
                size="small"
                icon={<EditRegular />}
                aria-label={`Edit ${model.id}`}
                onClick={() => setEdited(model)}
            >
                Edit
            </Button>
        ),
    };
    return (
        <>
            <ListPage
                title="Models"
                about="The models deployed for this installation. League 1 is the strongest. Prices are list prices in US dollars; a model without a price cannot be used with a budget."
                query={useQuery(modelsQuery)}
                columns={isAdmin ? [...COLUMNS, editing] : COLUMNS}
                rowKey={({ resource, id }) => `${resource}/${id}`}
                rowText={({ id, model, provider, resource, strengths }) =>
                    `${id} ${model} ${PROVIDERS[provider]} ${resource} ${strengths ?? ''}`
                }
                empty="No model is deployed yet."
            />
            {edited !== undefined && <NoteDialog model={edited} onClose={() => setEdited(undefined)} />}
        </>
    );
}
