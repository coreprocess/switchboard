import { MessageBar, MessageBarBody, makeStyles, mergeClasses } from '@fluentui/react-components';
import { useQuery } from '@tanstack/react-query';
import { placesQuery } from '../queries.ts';
import { Loaded } from '../ui/Loaded.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { WebLink } from '../ui/WebLink.tsx';

const useStyles = makeStyles({ place: { overflowWrap: 'anywhere' } });

/** The channels that belong to an agent, and the threads it writes in. */
export function PlaceList({ agentId }: { agentId: string }) {
    const styles = useStyles();
    const { column, small, flush } = useLayoutStyles();
    return (
        <Loaded query={useQuery(placesQuery(agentId))}>
            {({ channels, threads }) => (
                <div className={column}>
                    {channels.length + threads.length === 0 && <p className={mergeClasses(small, flush)}>None</p>}
                    {channels.map(({ id, name, group_name, url, problem }) => (
                        <div key={id} className={styles.place}>
                            <WebLink to={url}>{name}</WebLink>
                            <div className={small}>Channel of {group_name}</div>
                            {problem && (
                                <MessageBar intent="warning" layout="multiline">
                                    <MessageBarBody>{problem}</MessageBarBody>
                                </MessageBar>
                            )}
                        </div>
                    ))}
                    {threads.map(({ channel_id, channel_name, thread_id, title, url }) => (
                        <div key={`${channel_id}-${thread_id}`} className={styles.place}>
                            <WebLink to={url}>{title}</WebLink>
                            <div className={small}>Thread in {channel_name}</div>
                        </div>
                    ))}
                </div>
            )}
        </Loaded>
    );
}
