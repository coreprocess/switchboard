import type { ModelChoice } from '@this/switchboard-api/types.ts';
import { ChoiceField } from '../ui/fields.tsx';
import { InheritedChoice } from '../ui/InheritedChoice.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { AboutModel } from './AboutModel.tsx';
import { useModelChoices } from './useModelChoices.ts';
import { EFFORTS } from './words.ts';

type Props = { value: ModelChoice; onChange: (value: ModelChoice) => void };

/** Chooses one of the deployed models, and how much it thinks. */
export function ModelField({ value, onChange }: Props) {
    const { column, row, grow } = useLayoutStyles();
    return (
        <div className={column}>
            <div className={row}>
                <ChoiceField
                    className={grow}
                    label="Model"
                    isRequired
                    placeholder="Choose a model"
                    choices={useModelChoices(value.id)}
                    value={value.id}
                    onChange={(id) => onChange({ ...value, id })}
                />
                <InheritedChoice
                    label="Effort"
                    inherited="Model default"
                    choices={EFFORTS}
                    value={value.effort ?? undefined}
                    onChange={(effort) => onChange({ ...value, effort })}
                />
            </div>
            <AboutModel id={value.id} />
        </div>
    );
}
