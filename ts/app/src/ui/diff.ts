import { diffLines } from 'diff';

export type DiffLine = { kind: 'same' | 'added' | 'removed'; text: string };
export type DiffPart = { kind: 'lines'; lines: DiffLine[] } | { kind: 'skipped'; count: number };

/** Unchanged lines shown around a change. */
const CONTEXT = 3;

function toLines(text: string): string[] {
    const lines = text.split('\n');
    return lines.at(-1) === '' ? lines.slice(0, -1) : lines;
}

/** A missing line end at the end of one text is no change worth showing. */
function withLineEnd(text: string): string {
    return text === '' || text.endsWith('\n') ? text : `${text}\n`;
}

/** Every line of both texts, with what happened to it. */
export function compareLines(before: string, after: string): DiffLine[] {
    const changes = diffLines(withLineEnd(before), withLineEnd(after));
    return changes.flatMap(({ added, removed, value }) => {
        const kind = added ? 'added' : removed ? 'removed' : 'same';
        return toLines(value).map((text): DiffLine => ({ kind, text }));
    });
}

/** The changes with a little context; longer unchanged stretches become a count. Empty without changes. */
export function diffParts(before: string, after: string): DiffPart[] {
    const lines = compareLines(before, after);
    const isShown = new Array<boolean>(lines.length).fill(false);
    lines.forEach((line, index) => {
        if (line.kind !== 'same') {
            isShown.fill(true, Math.max(index - CONTEXT, 0), index + CONTEXT + 1);
        }
    });
    if (!isShown.includes(true)) {
        return [];
    }
    const parts: DiffPart[] = [];
    lines.forEach((line, index) => {
        const last = parts.at(-1);
        if (isShown[index]) {
            if (last?.kind === 'lines') {
                last.lines.push(line);
            } else {
                parts.push({ kind: 'lines', lines: [line] });
            }
        } else if (last?.kind === 'skipped') {
            last.count += 1;
        } else {
            parts.push({ kind: 'skipped', count: 1 });
        }
    });
    return parts;
}
