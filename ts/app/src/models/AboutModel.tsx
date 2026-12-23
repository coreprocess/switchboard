import { MessageBar, MessageBarBody } from '@fluentui/react-components';
import { useQuery } from '@tanstack/react-query';
import type { ModelView } from '@this/switchboard-api/types.ts';
import { modelsQuery } from '../queries.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { formatCompact, formatUsd } from '../ui/format.ts';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { ProcessingBadge } from './ProcessingBadge.tsx';
import { PROVIDERS } from './words.ts';

function factsOf(model: ModelView): string {
    return [
        `${PROVIDERS[model.provider]} ${model.model}`,
        model.league ? `league ${model.league}` : undefined,
        `${formatCompact(model.context_window)} tokens of context`,
        model.price
            ? `${formatUsd(model.price.input)} in, ${formatUsd(model.price.output)} out per million tokens`
            : 'no known price: cannot be used with a budget',
    ]
        .filter((fact) => fact !== undefined)
        .join(' · ');
}

/** What is known about the model with this name, or that it is not deployed. */
export function AboutModel({ id }: { id: string }) {
    const { column, rowCentered, small, flush } = useLayoutStyles();
    const models = useQuery(modelsQuery);
    const model = models.data?.find((one) => one.id === id);
    if (model !== undefined) {
        return (
            <div className={column}>
                <div className={rowCentered}>
                    <ProcessingBadge processing={model.processing} />
                    <span className={small}>{factsOf(model)}</span>
                </div>
                {model.strengths && <p className={`${flush} ${small}`}>{model.strengths}</p>}
            </div>
        );
    }
    if (models.data === undefined || id === '') {
        return <ErrorMessage error={models.error} title="The models could not be loaded" />;
    }
    return (
        <MessageBar intent="warning" layout="multiline">
            <MessageBarBody>
                The model “{id}” is not deployed any more. Agents cannot work with it: choose another one.
            </MessageBarBody>
        </MessageBar>
    );
}
