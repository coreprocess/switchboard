import { makeStyles, mergeClasses } from '@fluentui/react-components';
import { DismissRegular } from '@fluentui/react-icons';
import { useQuery } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import { api } from '../api.ts';
import { loopsQuery } from '../queries.ts';
import { ConfirmButton } from '../ui/ConfirmButton.tsx';
import { formatMoment } from '../ui/format.ts';
import { Loaded } from '../ui/Loaded.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { rhythmText } from './words.ts';

const useStyles = makeStyles({
    loop: { display: 'flex', alignItems: 'flex-start', gap: '8px' },
    text: { flex: 1, minWidth: 0, overflowWrap: 'anywhere' },
});

type Props = { agentId: string; isStopped: boolean; canEnd: boolean };

/** The messages an agent sends itself again and again. */
export function LoopList({ agentId, isStopped, canEnd }: Props) {
    const styles = useStyles();
    const { column, small, flush } = useLayoutStyles();
    return (
        <Loaded query={useQuery(loopsQuery(agentId))}>
            {(loops) =>
                loops.length === 0 ? (
                    <p className={mergeClasses(small, flush)}>None</p>
                ) : (
                    <div className={column}>
                        {isStopped && (
                            <p className={mergeClasses(small, flush)}>They rest until the agent gets a message.</p>
                        )}
                        {loops.map(({ id, message, rhythm, next_at }) => (
                            <div key={id} className={styles.loop}>
                                <div className={styles.text}>
                                    {message}
                                    <div className={small}>
                                        {rhythmText(rhythm)}
                                        {!isStopped && ` · next ${formatMoment(next_at)}`}
                                    </div>
                                </div>
                                {canEnd && (
                                    <ConfirmButton
                                        label="End"
                                        size="small"
                                        icon={<DismissRegular />}
                                        question="End this loop?"
                                        consequence={`The agent does not get “${message}” any more. It can set the loop up again itself.`}
                                        action={() => {
                                            const params = { path: { id: agentId, loop_id: id } };
                                            return answer(api.DELETE('/v1/agents/{id}/loops/{loop_id}', { params }));
                                        }}
                                    />
                                )}
                            </div>
                        ))}
                    </div>
                )
            }
        </Loaded>
    );
}
