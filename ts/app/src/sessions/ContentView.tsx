import { Button, makeStyles, Spinner, tokens } from '@fluentui/react-components';
import { ArrowDownloadRegular, DocumentRegular } from '@fluentui/react-icons';
import { useMutation, useQuery } from '@tanstack/react-query';
import type { ContentBlock, Source } from '@this/switchboard-api/types.ts';
import { useEffect, useState } from 'react';
import { fileContent } from '../api.ts';
import { CodeBlock } from '../ui/CodeBlock.tsx';
import { download } from '../ui/download.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { Markdown } from '../ui/Markdown.tsx';
import { useSessionId } from './SessionContext.ts';

const useStyles = makeStyles({
    image: {
        display: 'block',
        maxWidth: '100%',
        maxHeight: '320px',
        alignSelf: 'flex-start',
        borderRadius: tokens.borderRadiusMedium,
        border: `1px solid ${tokens.colorNeutralStroke2}`,
    },
    document: { alignSelf: 'flex-start' },
    plain: { margin: 0, whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' },
});

async function contentOf(sessionId: string, source: Source): Promise<Blob> {
    switch (source.type) {
        case 'file':
            return fileContent(sessionId, source.file_id);
        case 'text':
            return new Blob([source.data], { type: 'text/plain' });
        case 'base64': {
            const bytes = Uint8Array.from(atob(source.data), (character) => character.charCodeAt(0));
            return new Blob([bytes], { type: source.media_type });
        }
    }
}

function ImageView({ id, source }: { id: string; source: Source }) {
    const styles = useStyles();
    const sessionId = useSessionId();
    const content = useQuery({
        queryKey: ['content', sessionId, id],
        queryFn: () => contentOf(sessionId, source),
        staleTime: 'static',
    });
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
        return <ErrorMessage error={content.error} title="The picture cannot be shown" />;
    }
    return url === undefined ? <Spinner size="tiny" /> : <img className={styles.image} src={url} alt="Attachment" />;
}

export function DocumentView({ source, title }: { source: Source; title: string }) {
    const styles = useStyles();
    const sessionId = useSessionId();
    const saving = useMutation({
        mutationFn: async () => download(title, await contentOf(sessionId, source)),
    });
    return (
        <>
            <Button
                className={styles.document}
                size="small"
                icon={<DocumentRegular />}
                disabled={saving.isPending}
                onClick={() => saving.mutate()}
                title={`Download ${title}`}
            >
                {title}&ensp;
                <ArrowDownloadRegular aria-label="Download" />
            </Button>
            <ErrorMessage error={saving.error} />
        </>
    );
}

type Props = {
    id: string;
    content: ContentBlock[];
    /** Agents write Markdown, people write what they mean, tools return code. */
    textAs: 'markdown' | 'plain' | 'code';
};

export function ContentView({ id, content, textAs }: Props) {
    const styles = useStyles();
    return content.map((block, index) => {
        const key = `${id}-${index}`;
        if (block.type === 'image') {
            return <ImageView key={key} id={key} source={block.source} />;
        }
        if (block.type === 'document') {
            return <DocumentView key={key} source={block.source} title={block.title || 'Document'} />;
        }
        if (textAs === 'markdown') {
            return <Markdown key={key} text={block.text} />;
        }
        if (textAs === 'code') {
            return <CodeBlock key={key} text={block.text} label="Result" />;
        }
        return (
            <p key={key} className={styles.plain}>
                {block.text}
            </p>
        );
    });
}
