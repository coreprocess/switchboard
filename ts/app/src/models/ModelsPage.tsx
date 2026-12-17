import { useQuery } from '@tanstack/react-query';
import type { ModelInfo } from '@this/switchboard-api/types.ts';
import { modelsQuery } from '../queries.ts';
import type { Column } from '../ui/DataTable.tsx';
import { formatCompact, formatCount, formatUsd } from '../ui/format.ts';
import { ListPage } from '../ui/ListPage.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { ProcessingBadge } from './ProcessingBadge.tsx';
import { PROVIDERS } from './words.ts';

function Prices({ price }: { price: ModelInfo['price'] }) {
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

const columns: Column<ModelInfo>[] = [
    { label: 'Name', render: (model) => <strong>{model.id}</strong> },
    { label: 'Provider', render: (model) => PROVIDERS[model.provider] },
    { label: 'Model', render: (model) => `${model.model}, version ${model.version}` },
    { label: 'Processing', render: (model) => <ProcessingBadge processing={model.processing} /> },
    {
        label: 'Context window',
        isNumber: true,
        render: (model) => <span title={formatCount(model.context_window)}>{formatCompact(model.context_window)}</span>,
    },
    { label: 'In / out per million tokens', isNumber: true, render: (model) => <Prices price={model.price} /> },
    { label: 'Resource', render: (model) => model.resource },
];

export function ModelsPage() {
    return (
        <ListPage
            title="Models"
            about="The models deployed for this installation. Agents refer to them by name. Prices are list prices in US dollars; a model without a price cannot be used with a budget."
            query={useQuery(modelsQuery)}
            columns={columns}
            rowKey={(model) => `${model.resource}/${model.id}`}
            rowText={(model) => `${model.id} ${model.model} ${PROVIDERS[model.provider]} ${model.resource}`}
            empty="No model is deployed yet."
        />
    );
}
