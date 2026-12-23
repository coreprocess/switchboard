import { Button, makeStyles, Spinner, tokens } from '@fluentui/react-components';
import { ArrowDownloadRegular, DocumentRegular } from '@fluentui/react-icons';
import { useMutation, useQuery } from '@tanstack/react-query';
import type { FileRef } from '@this/switchboard-api/types.ts';
import { useEffect, useState } from 'react';
import { fileContent } from '../api.ts';
import { download } from '../ui/download.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { useAgentId } from './AgentContext.ts';
import { fileLabel } from './words.ts';

/** What browsers show as a picture. */
const PICTURES = new Set(['image/png', 'image/jpeg', 'image/gif', 'image/webp']);

const useStyles = makeStyles({
    picture: {
        display: 'block',
        maxWidth: '100%',
        maxHeight: '320px',
        alignSelf: 'flex-start',
        borderRadius: tokens.borderRadiusMedium,
        border: `1px solid ${tokens.colorNeutralStroke2}`,
    },
    file: { alignSelf: 'flex-start', maxWidth: '100%', overflowWrap: 'anywhere' },
});

type PictureProps = { id: string; name: string; load: () => Promise<Blob> };

/** A picture that is loaded with the sign-in of the person, which an `img` element cannot do by itself. */
export function Picture({ id, name, load }: PictureProps) {
    const styles = useStyles();
    const content = useQuery({ queryKey: ['content', useAgentId(), id], queryFn: load, staleTime: 'static' });
    const [url, setUrl] = useState<string>();
    useEffect(() => {
        if (content.data === undefined) {
            return undefined;
        }
        const created = URL.createObjectURL(content.data);
        setUrl(created);
        return () => URL.revokeObjectURL(created);
    }, [content.data]);

    if (content.error !== null) {
        return <ErrorMessage error={content.error} title={`${name} cannot be shown`} />;
    }
    return url === undefined ? <Spinner size="tiny" /> : <img className={styles.picture} src={url} alt={name} />;
}

type DownloadProps = { name: string; label: string; load: () => Promise<Blob> };

export function DownloadButton({ name, label, load }: DownloadProps) {
    const styles = useStyles();
    const saving = useMutation({
        mutationFn: async () => download(name, await load()),
        meta: { changesNothing: true },
    });
    return (
        <>
            <Button
                className={styles.file}
                size="small"
                icon={<DocumentRegular />}
                disabled={saving.isPending}
                onClick={() => saving.mutate()}
                title={`Download ${name}`}
            >
                {label}&ensp;
                <ArrowDownloadRegular aria-label="Download" />
            </Button>
            <ErrorMessage error={saving.error} />
        </>
    );
}

/** A file of a message: pictures are shown, and everything can be downloaded. */
export function FileView({ file }: { file: FileRef }) {
    const agentId = useAgentId();
    const load = () => fileContent(agentId, file.id);
    return (
        <>
            {PICTURES.has(file.media_type) && <Picture id={file.id} name={file.name} load={load} />}
            <DownloadButton name={file.name} label={fileLabel(file)} load={load} />
        </>
    );
}
