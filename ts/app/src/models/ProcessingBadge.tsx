import { Badge, makeStyles } from '@fluentui/react-components';
import { GlobeRegular, ShieldCheckmarkRegular } from '@fluentui/react-icons';
import type { Processing } from '@this/switchboard-api/types.ts';
import { processingText, staysInEu } from './words.ts';

const useStyles = makeStyles({ badge: { whiteSpace: 'nowrap' } });

export function ProcessingBadge({ processing }: { processing: Processing }) {
    const isInEu = staysInEu(processing);
    return (
        <Badge
            className={useStyles().badge}
            appearance="tint"
            color={isInEu ? 'success' : 'warning'}
            icon={isInEu ? <ShieldCheckmarkRegular /> : <GlobeRegular />}
        >
            {processingText(processing)}
        </Badge>
    );
}
