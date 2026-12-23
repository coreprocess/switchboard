import { Button, makeStyles, tokens } from '@fluentui/react-components';
import { HistoryRegular } from '@fluentui/react-icons';
import { useInfiniteQuery } from '@tanstack/react-query';
import type { Memory, MemoryActor, MemoryVersion } from '@this/switchboard-api/types.ts';
import { memoryVersionsQuery } from '../queries.ts';
import { ConfirmButton } from '../ui/ConfirmButton.tsx';
import { DiffView } from '../ui/DiffView.tsx';
import { formatMoment } from '../ui/format.ts';
import { Loaded } from '../ui/Loaded.tsx';
import { useNotify } from '../ui/notify.tsx';
import { TextLink } from '../ui/TextLink.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { ABSENT, writeMemory } from './writeMemory.ts';

const useStyles = makeStyles({
    list: { listStyleType: 'none', margin: 0, padding: 0, display: 'flex', flexDirection: 'column', gap: '16px' },
    entry: {
        display: 'flex',
        flexDirection: 'column',
        gap: '8px',
        paddingTop: '12px',
        borderTop: `1px solid ${tokens.colorNeutralStroke2}`,
    },
    what: { flex: '1 1 260px' },
});

function Actor({ actor }: { actor: MemoryActor }) {
    switch (actor.type) {
        case 'agent':
            return <TextLink to={`/agents/${actor.agent_id}`}>{actor.name}</TextLink>;
        case 'person':
            return <strong>{actor.name}</strong>;
    }
}

const contentAfter = (version: MemoryVersion | undefined) =>
    version?.operation === 'written' ? (version.content ?? '') : '';

type Props = {
    storeId: string;
    path: string;
    /** The file as it is now; absent when it was deleted. */
    current: Memory | undefined;
    canEdit: boolean;
};

/** Who changed a file, what they changed, and the way back. */
export function MemoryHistory({ storeId, path, current, canEdit }: Props) {
    const styles = useStyles();
    const { rowCentered, quiet } = useLayoutStyles();
    const notify = useNotify();
    const history = useInfiniteQuery(memoryVersionsQuery(storeId, path));
    return (
        <Loaded query={history}>
            {({ pages }) => {
                const versions = pages.flatMap(({ data }) => data);
                return (
                    <>
                        <ol className={styles.list}>
                            {versions.map((version, index) => {
                                const isDeletion = version.operation === 'deleted';
                                const isOldest = index === versions.length - 1;
                                const before = contentAfter(versions[index + 1]);
                                const isCurrent = index === 0 && current !== undefined;
                                return (
                                    <li key={version.id} className={styles.entry}>
                                        <div className={rowCentered}>
                                            <span className={styles.what}>
                                                {isDeletion ? 'Deleted' : 'Written'} by <Actor actor={version.actor} />,{' '}
                                                {formatMoment(version.created_at)}
                                                {isCurrent && ' (current)'}
                                            </span>
                                            {canEdit && !isCurrent && (
                                                <ConfirmButton
                                                    label={isDeletion ? 'Restore the deleted file' : 'Restore'}
                                                    size="small"
                                                    icon={<HistoryRegular />}
                                                    question={`Restore “${path}” as of ${formatMoment(version.created_at)}?`}
                                                    consequence="The content is written again as a new change; nothing is lost."
                                                    action={() =>
                                                        writeMemory(
                                                            storeId,
                                                            path,
                                                            version.content ?? '',
                                                            current?.content_sha256 ?? ABSENT
                                                        )
                                                    }
                                                    onDone={() => notify(`Restored ${path}`)}
                                                />
                                            )}
                                        </div>
                                        {isOldest && history.hasNextPage ? (
                                            <span className={quiet}>
                                                What changed is shown together with the older changes.
                                            </span>
                                        ) : (
                                            <DiffView
                                                before={isDeletion ? (version.content ?? '') : before}
                                                after={contentAfter(version)}
                                            />
                                        )}
                                    </li>
                                );
                            })}
                        </ol>
                        {history.hasNextPage && (
                            <Button disabled={history.isFetchingNextPage} onClick={() => history.fetchNextPage()}>
                                Show older changes
                            </Button>
                        )}
                    </>
                );
            }}
        </Loaded>
    );
}
