// Light, dark, or as the system is set: what a person can choose for the app.

const APPEARANCES = ['system', 'light', 'dark'] as const;
export type Appearance = (typeof APPEARANCES)[number];

/** What a stored or chosen value says; anything else leaves it to the system. */
export function readAppearance(value: string | null | undefined): Appearance {
    return APPEARANCES.find((appearance) => appearance === value) ?? 'system';
}

/** Whether the app is dark, with what the person chose and how the system is set. */
export function isDark(appearance: Appearance, isSystemDark: boolean): boolean {
    return appearance === 'system' ? isSystemDark : appearance === 'dark';
}
