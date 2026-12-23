import type { Deviations, ModelChoice } from '@this/switchboard-api/types.ts';
import { AboutModel } from '../models/AboutModel.tsx';
import { useModelChoices } from '../models/useModelChoices.ts';
import { EFFORTS, effortText } from '../models/words.ts';
import { InheritedChoice } from '../ui/InheritedChoice.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';

type Chosen = Pick<Deviations, 'model' | 'effort'>;
type Props = {
    inherited: ModelChoice;
    /** Where it is inherited from, in words. */
    from: string;
    value: Chosen;
    onChange: (value: Chosen) => void;
};

/** The model an agent inherits, or another one; the same for how much it thinks. */
export function InheritedModel({ inherited, from, value, onChange }: Props) {
    const { column, row, grow } = useLayoutStyles();
    const { model, effort } = value;
    return (
        <div className={column}>
            <div className={row}>
                <InheritedChoice
                    className={grow}
                    label="Model"
                    inherited={`${inherited.id} – from ${from}`}
                    choices={useModelChoices(model ?? undefined)}
                    value={model ?? undefined}
                    onChange={(chosen) => onChange({ model: chosen })}
                />
                <InheritedChoice
                    label="Effort"
                    // another model works at its own default
                    inherited={model ? 'Model default' : `${effortText(inherited.effort)} – from ${from}`}
                    choices={EFFORTS}
                    value={effort ?? undefined}
                    onChange={(chosen) => onChange({ effort: chosen })}
                />
            </div>
            <AboutModel id={model ?? inherited.id} />
        </div>
    );
}
