// The workspace someone chooses travels with the navigation that shows it. Whoever stays on a page after all, because
// of unsaved changes, stays in its workspace, too.

export function withSpace(id: string) {
    return { space: id };
}

/** The workspace in the state of a location, if someone chose one on the way there. */
export function chosenSpace(state: unknown): string | undefined {
    const isChoice = typeof state === 'object' && state !== null && 'space' in state;
    return isChoice && typeof state.space === 'string' ? state.space : undefined;
}
