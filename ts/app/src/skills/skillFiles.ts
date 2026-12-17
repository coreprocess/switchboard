// Folders from the browser's picker, and the files of a skill as the server takes and gives them.

import type { EncodedFile } from '@this/switchboard-api/types.ts';

/** What operating systems and tools leave in folders. */
const LEFTOVERS = new Set(['.DS_Store', 'Thumbs.db', 'desktop.ini', '.git', '__MACOSX', 'node_modules', '__pycache__']);
const CHUNK = 0x8000;

export type FolderFile = { path: string; file: File };

/** The files of a chosen folder, with paths inside of it. */
export function folderFiles(files: Iterable<File>): FolderFile[] {
    return [...files].flatMap((file) => {
        const [, ...parts] = file.webkitRelativePath.split('/');
        return parts.some((part) => LEFTOVERS.has(part)) ? [] : [{ path: parts.join('/'), file }];
    });
}

export function toBase64(bytes: Uint8Array): string {
    let binary = '';
    for (let start = 0; start < bytes.length; start += CHUNK) {
        binary += String.fromCharCode(...bytes.subarray(start, start + CHUNK));
    }
    return btoa(binary);
}

export function fromBase64(text: string): Uint8Array<ArrayBuffer> {
    return Uint8Array.from(atob(text), (character) => character.charCodeAt(0));
}

export function encodeFiles(files: FolderFile[]): Promise<EncodedFile[]> {
    return Promise.all(
        files.map(async ({ path, file }) => ({ path, content: toBase64(new Uint8Array(await file.arrayBuffer())) }))
    );
}

/** The file's text; nothing when it is not text. */
export function textContent({ content }: EncodedFile): string | undefined {
    try {
        return new TextDecoder('utf-8', { fatal: true }).decode(fromBase64(content));
    } catch {
        return undefined;
    }
}
