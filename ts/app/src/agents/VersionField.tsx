import { ChoiceField } from '../ui/fields.tsx';

type Props = {
    label: string;
    /** The newest version; unknown while it loads. */
    latest: number | undefined;
    value: number | null | undefined;
    onChange: (version: number | undefined) => void;
};

/** The newest version at the start of every session, or one that stays. */
export function VersionField({ label, latest = 0, value, onChange }: Props) {
    const count = Math.max(latest, value ?? 0);
    const versions = Array.from({ length: count }, (_, index) => String(count - index));
    return (
        <ChoiceField
            label={label}
            choices={[
                { value: '', label: latest > 0 ? `Newest (now ${latest})` : 'Newest' },
                ...versions.map((version) => ({ value: version, label: `Version ${version}` })),
            ]}
            value={value ? String(value) : ''}
            onChange={(version) => onChange(version === '' ? undefined : Number(version))}
        />
    );
}
