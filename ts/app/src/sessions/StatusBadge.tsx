import { Badge } from '@fluentui/react-components';
import type { SessionStatus, StopReason } from '@this/switchboard-api/types.ts';
import { statusLook } from './words.ts';

type Props = { status: SessionStatus; stopReason: StopReason | null | undefined };

export function StatusBadge({ status, stopReason }: Props) {
    const { text, color } = statusLook(status, stopReason);
    return (
        <Badge appearance="tint" color={color}>
            {text}
        </Badge>
    );
}
