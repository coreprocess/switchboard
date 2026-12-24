import { AppsListDetailRegular } from '@fluentui/react-icons';
import type { MessageArtifact } from '@this/switchboard-api/types.ts';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { WebLink } from '../ui/WebLink.tsx';
import { artifactNote } from './words.ts';

/** An artifact whose address is in a message, and whether the agent got it. */
export function ArtifactView({ artifact }: { artifact: MessageArtifact }) {
    const { small, rowCentered } = useLayoutStyles();
    const { id, details } = artifact;
    return (
        <div className={rowCentered}>
            <AppsListDetailRegular aria-label="Artifact" />
            <span>
                <WebLink to={details?.address}>{details?.title ?? id}</WebLink>{' '}
                <span className={small}>{artifactNote(artifact)}</span>
            </span>
        </div>
    );
}
