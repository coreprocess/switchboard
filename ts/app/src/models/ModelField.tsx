import { MessageBar, MessageBarBody } from '@fluentui/react-components';
import { useQuery } from '@tanstack/react-query';
import type { Effort, ModelConfig, ModelInfo } from '@this/switchboard-api/types.ts';
import { modelsQuery } from '../queries.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { type Choice, ChoiceField } from '../ui/fields.tsx';
import { formatCompact, formatUsd } from '../ui/format.ts';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { ProcessingBadge } from './ProcessingBadge.tsx';
import { PROVIDERS, processingText } from './words.ts';

const EFFORTS: Choice<Effort | ''>[] = [
    { value: '', label: 'Model default' },
    { value: 'low', label: 'Low' },
    { value: 'medium', label: 'Medium' },
    { value: 'high', label: 'High' },
    { value: 'xhigh', label: 'Extra high' },
    { value: 'max', label: 'Maximum' },
];

function About({ model }: { model: ModelInfo }) {
    const { rowCentered, small } = useLayoutStyles();
    const facts = [
        `${PROVIDERS[model.provider]} ${model.model}`,
        `${formatCompact(model.context_window)} tokens of context`,
        model.price
            ? `${formatUsd(model.price.input)} in, ${formatUsd(model.price.output)} out per million tokens`
            : 'no known price: cannot be used with a budget',
    ];
    return (
        <div className={rowCentered}>
            <ProcessingBadge processing={model.processing} />
            <span className={small}>{facts.join(' · ')}</span>
        </div>
    );
}

type Props = { label: string; value: ModelConfig; onChange: (value: ModelConfig) => void };

/** Chooses one of the deployed models, and how much it thinks. */
export function ModelField({ label, value, onChange }: Props) {
    const { column, row, grow } = useLayoutStyles();
    const models = useQuery(modelsQuery);
    const chosen = models.data?.find((model) => model.id === value.id);
    const isGone = models.data !== undefined && value.id !== '' && chosen === undefined;
    const choices = (models.data ?? []).map((model) => ({
        value: model.id,
        label: `${model.id} – ${PROVIDERS[model.provider]}, ${processingText(model.processing)}`,
    }));
    if (value.id !== '' && chosen === undefined) {
        // what the agent names stays visible, also when it is not deployed or the list did not load
        choices.unshift({ value: value.id, label: isGone ? `${value.id} (not deployed)` : value.id });
    }
    return (
        <div className={column}>
            <div className={row}>
                <ChoiceField
                    className={grow}
                    label={label}
                    isRequired
                    placeholder="Choose a model"
                    choices={choices}
                    value={value.id}
                    onChange={(id) => onChange({ ...value, id })}
                />
                <ChoiceField
                    label="Effort"
                    choices={EFFORTS}
                    value={value.effort ?? ''}
                    onChange={(effort) => onChange({ ...value, effort: effort === '' ? undefined : effort })}
                />
            </div>
            {chosen !== undefined && <About model={chosen} />}
            {isGone && (
                <MessageBar intent="warning" layout="multiline">
                    <MessageBarBody>
                        The model “{value.id}” is not deployed any more. Sessions with it cannot start: choose another
                        one.
                    </MessageBarBody>
                </MessageBar>
            )}
            <ErrorMessage error={models.error} title="The models could not be loaded" />
        </div>
    );
}
