import type { MessageInput } from '@this/switchboard-api/types.ts';
import { uploadFile } from '../api.ts';
import { formatBytes } from '../ui/format.ts';

/** The most the server takes for one file. */
const MAX_BYTES = 30 * 1024 * 1024;

/** Why a file cannot come along; a file without content would be refused, too. */
export function fileProblem({ name, size }: Pick<File, 'name' | 'size'>): string | undefined {
    if (size === 0) {
        return `${name} is empty.`;
    }
    return size > MAX_BYTES ? `${name} is larger than ${formatBytes(MAX_BYTES)}.` : undefined;
}

/** Uploads what comes along, and makes a message of it. */
export async function toMessage(text: string, files: File[]): Promise<MessageInput> {
    return { text: text.trim(), file_ids: await Promise.all(files.map(uploadFile)) };
}
