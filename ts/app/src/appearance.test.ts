import { describe, expect, it } from 'vitest';
import { isDark, readAppearance } from './appearance.ts';

describe('readAppearance', () => {
    it('takes what a person can choose', () => {
        expect(readAppearance('light')).toBe('light');
        expect(readAppearance('dark')).toBe('dark');
        expect(readAppearance('system')).toBe('system');
    });

    it('leaves everything else to the system', () => {
        expect(readAppearance(null)).toBe('system');
        expect(readAppearance(undefined)).toBe('system');
        expect(readAppearance('')).toBe('system');
        expect(readAppearance('Dark')).toBe('system');
    });
});

describe('isDark', () => {
    it('follows the system until a person chooses', () => {
        expect(isDark('system', true)).toBe(true);
        expect(isDark('system', false)).toBe(false);
    });

    it('follows the choice against the system', () => {
        expect(isDark('light', true)).toBe(false);
        expect(isDark('dark', false)).toBe(true);
    });
});
