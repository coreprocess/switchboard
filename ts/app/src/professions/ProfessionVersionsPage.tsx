import { Button } from '@fluentui/react-components';
import { useQuery } from '@tanstack/react-query';
import type { Profession } from '@this/switchboard-api/types.ts';
import { useParams, useSearchParams } from 'react-router';
import { professionVersionsQuery } from '../queries.ts';
import { OfSpace } from '../spaces/SpaceProvider.tsx';
import { type Column, DataTable } from '../ui/DataTable.tsx';
import { ChoiceField } from '../ui/fields.tsx';
import { formatMoment } from '../ui/format.ts';
import { Loaded } from '../ui/Loaded.tsx';
import { useNotify } from '../ui/notify.tsx';
import { Page } from '../ui/Page.tsx';
import { Section } from '../ui/Section.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { ProfessionComparison } from './ProfessionComparison.tsx';
import { PROFESSION_NAMES } from './professionForm.ts';
import { changedParts } from './professionParts.ts';
import { RestoreButton } from './RestoreButton.tsx';

/** The versions of a profession, newest first, and what changed between two of them. */
function Versions({ versions, latest }: { versions: Profession[]; latest: Profession }) {
    const { row, small } = useLayoutStyles();
    const notify = useNotify();
    const [params, setParams] = useSearchParams();
    const find = (name: string, fallback: Profession) =>
        versions.find(({ version }) => version === Number(params.get(name))) ?? fallback;
    const after = find('to', latest);
    const before = find('from', versions.find(({ version }) => version === after.version - 1) ?? after);

    const compare = (from: number, to: number) =>
        setParams({ from: String(from), to: String(to) }, { replace: true, preventScrollReset: true });
    const choices = versions.map(({ version }) => ({ value: String(version), label: `Version ${version}` }));

    const columns: Column<Profession>[] = [
        {
            label: 'Version',
            render: ({ version }) => (
                <>
                    {version} {version === latest.version && <span className={small}>newest</span>}
                </>
            ),
        },
        { label: 'Saved', render: ({ updated_at }) => formatMoment(updated_at) },
        { label: 'By', render: ({ updated_by }) => updated_by?.name ?? 'Switchboard' },
        {
            label: 'Changed',
            render: (profession) => {
                const previous = versions.find(({ version }) => version === profession.version - 1);
                return previous === undefined
                    ? 'First version'
                    : changedParts(previous, profession)
                          .map((part) => PROFESSION_NAMES[part])
                          .join(', ');
            },
        },
        {
            label: 'Actions',
            hasControls: true,
            render: (profession) => (
                <div className={row}>
                    {profession.version > 1 && (
                        <Button size="small" onClick={() => compare(profession.version - 1, profession.version)}>
                            Show changes
                        </Button>
                    )}
                    {profession.version !== latest.version && (
                        <RestoreButton
                            profession={profession}
                            latest={latest}
                            onDone={() => {
                                notify(`Restored version ${profession.version}`);
                                setParams({}, { replace: true });
                            }}
                        />
                    )}
                </div>
            ),
        },
    ];

    return (
        <>
            <DataTable label="Versions" rows={versions} columns={columns} rowKey={({ version }) => String(version)} />
            {versions.length > 1 && (
                <Section title="Compare">
                    <div className={row}>
                        <ChoiceField
                            label="From"
                            choices={choices}
                            value={String(before.version)}
                            onChange={(version) => compare(Number(version), after.version)}
                        />
                        <ChoiceField
                            label="To"
                            choices={choices}
                            value={String(after.version)}
                            onChange={(version) => compare(before.version, Number(version))}
                        />
                    </div>
                    <ProfessionComparison before={before} after={after} />
                </Section>
            )}
        </>
    );
}

export function ProfessionVersionsPage() {
    const { id = '' } = useParams();
    const query = useQuery(professionVersionsQuery(id));
    return (
        <Loaded query={query} parent={{ label: 'Professions', to: '/professions' }}>
            {(versions) => {
                const latest = versions[0];
                return (
                    latest && (
                        <OfSpace spaceId={latest.space_id}>
                            <Page
                                title={`Versions of ${latest.name}`}
                                parent={{ label: latest.name, to: `/professions/${id}` }}
                            >
                                <Versions versions={versions} latest={latest} />
                            </Page>
                        </OfSpace>
                    )
                );
            }}
        </Loaded>
    );
}
