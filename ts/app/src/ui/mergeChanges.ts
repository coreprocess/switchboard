// Brings the changes of two people together, field by field.

export function isSame(one: unknown, other: unknown): boolean {
    return JSON.stringify(one) === JSON.stringify(other);
}

/**
 * Puts a person's changes on top of a newer state that someone else saved. `clashes` names what both changed: there
 * the person's own value stays.
 */
export function mergeChanges<Fields extends object>(base: Fields, mine: Fields, theirs: Fields) {
    const merged: Fields = { ...theirs };
    const clashes: Extract<keyof Fields, string>[] = [];
    for (const field in mine) {
        if (isSame(mine[field], base[field])) {
            continue;
        }
        merged[field] = mine[field];
        if (!isSame(theirs[field], base[field]) && !isSame(theirs[field], mine[field])) {
            clashes.push(field);
        }
    }
    return { merged, clashes };
}
