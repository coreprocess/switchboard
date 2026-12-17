// Files people add to a message: checked here, so that the person hears at once what an agent cannot read.

import type { ContentBlock } from '@this/switchboard-api/types.ts';
import { uploadFile } from '../api.ts';

/** What models take as a picture. */
const IMAGE_TYPES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'];
const PDF = 'application/pdf';
/** Larger files are stored, but not shown to the model. */
const MAX_BYTES = 10 * 1024 * 1024;

/** Why the agent could not read the file; nothing when it can. */
export async function fileProblem(file: File): Promise<string | undefined> {
    if (file.size === 0) {
        return `${file.name} is empty.`;
    }
    if (file.size > MAX_BYTES) {
        return `${file.name} is larger than 10 MB, the most an agent is shown.`;
    }
    if (IMAGE_TYPES.includes(file.type) || file.type === PDF || (await isText(file))) {
        return undefined;
    }
    return `${file.name} is no picture (PNG, JPEG, GIF, WebP), PDF or text file, so the agent could not read it.`;
}

async function isText(file: File): Promise<boolean> {
    const decoder = new TextDecoder('utf-8', { fatal: true });
    const bytes = await file.arrayBuffer();
    try {
        decoder.decode(bytes);
        return true;
    } catch {
        return false;
    }
}

/** Stores the files and puts the message together. */
export async function messageContent(text: string, files: File[]): Promise<ContentBlock[]> {
    const attachments = await Promise.all(
        files.map(async (file): Promise<ContentBlock> => {
            const source = { type: 'file', file_id: await uploadFile(file) } as const;
            return IMAGE_TYPES.includes(file.type)
                ? { type: 'image', source }
                : { type: 'document', source, title: file.name };
        })
    );
    const written = text.trim();
    return written === '' ? attachments : [...attachments, { type: 'text', text: written }];
}
