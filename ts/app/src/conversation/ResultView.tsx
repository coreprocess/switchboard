import type { ContentBlock, ContentSource } from '@this/switchboard-api/types.ts';
import { fileContent } from '../api.ts';
import { CodeBlock } from '../ui/CodeBlock.tsx';
import { useAgentId } from './AgentContext.ts';
import { DownloadButton, Picture } from './FileView.tsx';

async function contentOf(agentId: string, source: ContentSource): Promise<Blob> {
    switch (source.type) {
        case 'file':
            return fileContent(agentId, source.file_id);
        case 'text':
            return new Blob([source.data], { type: 'text/plain' });
        case 'base64': {
            const bytes = Uint8Array.from(atob(source.data), (character) => character.charCodeAt(0));
            return new Blob([bytes], { type: source.media_type });
        }
    }
}

/** What a tool gave back. */
export function ResultView({ id, content }: { id: string; content: ContentBlock[] }) {
    const agentId = useAgentId();
    return content.map((block, index) => {
        const key = `${id}-${index}`;
        if (block.type === 'text') {
            return <CodeBlock key={key} text={block.text} label="Result" />;
        }
        const load = () => contentOf(agentId, block.source);
        if (block.type === 'image') {
            return <Picture key={key} id={key} name="Picture" load={load} />;
        }
        const title = block.title || 'Document';
        return <DownloadButton key={key} name={title} label={title} load={load} />;
    });
}
