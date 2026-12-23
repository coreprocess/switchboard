import { HistoryRegular } from '@fluentui/react-icons';
import { useQueryClient } from '@tanstack/react-query';
import type { Profession } from '@this/switchboard-api/types.ts';
import { affectedNote } from '../affected/AffectedNote.tsx';
import { ConfirmButton } from '../ui/ConfirmButton.tsx';
import { restorableQuery } from './restore.ts';
import { saveProfession } from './saveProfession.ts';

type Props = {
    /** The old version. */
    profession: Profession;
    latest: Profession;
    onDone: () => void;
};

export function RestoreButton({ profession, latest, onDone }: Props) {
    const queries = useQueryClient();
    return (
        <ConfirmButton
            label="Restore as new version"
            size="small"
            icon={<HistoryRegular />}
            question={`Restore version ${profession.version} of “${latest.name}”?`}
            consequence={async (client) => {
                const { leftOut } = await client.fetchQuery(restorableQuery(profession));
                return affectedNote(
                    client,
                    'professions',
                    latest.id,
                    <>
                        It is saved again as version {latest.version + 1}, and its agents follow it. No version is lost.
                        {leftOut && <strong> {leftOut}</strong>}
                    </>
                );
            }}
            action={async () => {
                const { spec } = await queries.fetchQuery(restorableQuery(profession));
                return saveProfession(latest.id, latest.version, spec);
            }}
            onDone={onDone}
        />
    );
}
