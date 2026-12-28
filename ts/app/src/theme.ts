import { type BrandVariants, createDarkTheme, createLightTheme, type Theme } from '@fluentui/react-components';
import { useSyncExternalStore } from 'react';

const brand: BrandVariants = {
    10: '#020505',
    20: '#0b1c1c',
    30: '#0e2f2f',
    40: '#0f3d3d',
    50: '#0f4c4c',
    60: '#0e5b5b',
    70: '#0c6a6b',
    80: '#0a7a7b',
    90: '#1f898a',
    100: '#3f9899',
    110: '#5aa6a7',
    120: '#74b5b5',
    130: '#8dc3c4',
    140: '#a7d2d2',
    150: '#c1e0e0',
    160: '#dbefef',
};

const light = createLightTheme(brand);
const dark: Theme = {
    ...createDarkTheme(brand),
    colorBrandForeground1: brand[120],
    colorBrandForeground2: brand[130],
    colorBrandForegroundLink: brand[120],
};

const prefersDark = window.matchMedia('(prefers-color-scheme: dark)');

function subscribe(onChange: () => void) {
    prefersDark.addEventListener('change', onChange);
    return () => prefersDark.removeEventListener('change', onChange);
}

/** Whether the system is set to dark. */
export function useIsDark(): boolean {
    return useSyncExternalStore(subscribe, () => prefersDark.matches);
}

/** Light or dark, as the system is set. */
export function useSystemTheme(): Theme {
    return useIsDark() ? dark : light;
}
