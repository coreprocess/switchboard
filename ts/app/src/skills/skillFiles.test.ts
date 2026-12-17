import { expect, test } from 'vitest';
import { encodeFiles, folderFiles, fromBase64, textContent, toBase64 } from './skillFiles.ts';

/** A file as the folder picker of a browser gives it. */
function picked(webkitRelativePath: string, content: BlobPart = 'x') {
    const name = webkitRelativePath.split('/').at(-1) ?? '';
    return Object.defineProperty(new File([content], name), 'webkitRelativePath', { value: webkitRelativePath });
}

test('paths begin inside the chosen folder, and leftovers stay out', () => {
    const files = ['ops/SKILL.md', 'ops/scripts/run.py', 'ops/.DS_Store', 'ops/.git/config', 'ops/.env.example'];
    expect(folderFiles(files.map((path) => picked(path))).map(({ path }) => path)).toEqual([
        'SKILL.md',
        'scripts/run.py',
        '.env.example',
    ]);
});

test('content survives base64, whatever its size', async () => {
    const bytes = Uint8Array.from({ length: 100_000 }, (_, index) => index % 256);
    expect(fromBase64(toBase64(bytes))).toEqual(bytes);
    const [encoded] = await encodeFiles(folderFiles([picked('ops/SKILL.md', 'Grüße')]));
    expect(encoded && textContent(encoded)).toBe('Grüße');
});

test('what is not text says so', () => {
    expect(textContent({ path: 'a.bin', content: toBase64(Uint8Array.from([0xff, 0xfe])) })).toBeUndefined();
});
