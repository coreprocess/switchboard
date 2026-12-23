// How Adaptive Cards look here: the colours are those of the app's theme, so that they follow light and dark.

import { tokens } from '@fluentui/react-components';
import { HostConfig } from 'adaptivecards';

const colour = (value: string) => ({ default: value, subtle: value });

const foregroundColors = {
    default: { default: tokens.colorNeutralForeground1, subtle: tokens.colorNeutralForeground2 },
    dark: { default: tokens.colorNeutralForeground1, subtle: tokens.colorNeutralForeground2 },
    light: { default: tokens.colorNeutralForeground2, subtle: tokens.colorNeutralForeground3 },
    accent: colour(tokens.colorBrandForeground1),
    good: colour(tokens.colorPaletteGreenForeground1),
    warning: colour(tokens.colorPaletteDarkOrangeForeground1),
    attention: colour(tokens.colorPaletteRedForeground1),
};

const container = (backgroundColor: string) => ({ backgroundColor, foregroundColors });

export const hostConfig = new HostConfig({
    supportsInteractivity: true,
    fontFamily: tokens.fontFamilyBase,
    fontSizes: { small: 12, default: 14, medium: 16, large: 20, extraLarge: 24 },
    fontWeights: { lighter: 400, default: 400, bolder: 600 },
    spacing: { small: 4, default: 8, medium: 12, large: 20, extraLarge: 28, padding: 12 },
    separator: { lineThickness: 1, lineColor: tokens.colorNeutralStroke2 },
    containerStyles: {
        default: container('transparent'),
        emphasis: container(tokens.colorNeutralBackground3),
        accent: container(tokens.colorBrandBackground2),
        good: container(tokens.colorPaletteGreenBackground1),
        warning: container(tokens.colorPaletteYellowBackground1),
        attention: container(tokens.colorPaletteRedBackground1),
    },
    actions: {
        maxActions: 20,
        spacing: 'default',
        buttonSpacing: 8,
        showCard: { actionMode: 'inline', inlineTopMargin: 8 },
        actionsOrientation: 'horizontal',
        actionAlignment: 'left',
    },
    adaptiveCard: { allowCustomStyle: false },
    factSet: {
        title: { weight: 'bolder', wrap: true, maxWidth: 200 },
        value: { wrap: true },
        spacing: 12,
    },
});
