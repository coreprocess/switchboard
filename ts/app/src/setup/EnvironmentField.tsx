import { useQuery } from '@tanstack/react-query';
import { environmentsQuery } from '../queries.ts';
import { useSpace } from '../spaces/SpaceContext.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { ChoiceField } from '../ui/fields.tsx';
import { InheritedChoice } from '../ui/InheritedChoice.tsx';

function useEnvironments() {
    const environments = useQuery(environmentsQuery(useSpace().id));
    return {
        error: environments.error,
        choices: (environments.data ?? []).map(({ id, name }) => ({ value: id, label: name })),
    };
}

type Props = { value: string; onChange: (value: string) => void };

/** The environment an agent works in: its packages, its network, its tools. */
export function EnvironmentField({ value, onChange }: Props) {
    const { choices, error } = useEnvironments();
    return (
        <>
            <ChoiceField
                label="Environment"
                isRequired
                placeholder="Choose an environment"
                choices={choices}
                value={value}
                onChange={onChange}
            />
            <ErrorMessage error={error} />
        </>
    );
}

type InheritedProps = {
    inherited: string;
    /** Where it is inherited from, in words. */
    from: string;
    value: string | undefined;
    onChange: (value: string | undefined) => void;
};

export function InheritedEnvironment({ inherited, from, value, onChange }: InheritedProps) {
    const { choices, error } = useEnvironments();
    const name = choices.find((choice) => choice.value === inherited)?.label ?? inherited;
    return (
        <>
            <InheritedChoice
                label="Environment"
                inherited={`${name} – from ${from}`}
                choices={choices}
                value={value}
                onChange={onChange}
            />
            <ErrorMessage error={error} />
        </>
    );
}
