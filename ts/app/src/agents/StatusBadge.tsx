import { Badge } from '@fluentui/react-components';
import type { Agent } from '@this/switchboard-api/types.ts';
import { countText, statusLook } from './words.ts';

type Props = { agent: Pick<Agent, 'status' | 'blocked' | 'is_stopped' | 'running_calls'> };

/** What the agent does. It may sleep while tools still work for it. */
export function StatusBadge({ agent }: Props) {
    const { text, color } = statusLook(agent);
    const { running_calls: calls } = agent;
    return (
        <>
            <Badge appearance="tint" color={color} title={agent.blocked?.reason}>
                {text}
            </Badge>
            {calls > 0 && (
                <Badge appearance="outline" color="brand">
                    {countText(calls, 'call')} running
                </Badge>
            )}
        </>
    );
}
