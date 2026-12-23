import { makeStyles, tokens } from '@fluentui/react-components';
import { AdaptiveCard, ExecuteAction, OpenUrlAction, SubmitAction } from 'adaptivecards';
import { useEffect, useRef } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { BareMarkdown } from '../ui/Markdown.tsx';
import { webAddress } from '../ui/webAddress.ts';
import { hostConfig } from './hostConfig.ts';
import { safeCard } from './safeCard.ts';

AdaptiveCard.onProcessMarkdown = (text, result) => {
    result.outputHtml = renderToStaticMarkup(<BareMarkdown text={text} />);
    result.didProcess = true;
};

const field = {
    boxSizing: 'border-box',
    width: '100%',
    padding: '6px 10px',
    border: `1px solid ${tokens.colorNeutralStroke1}`,
    borderRadius: tokens.borderRadiusMedium,
    color: tokens.colorNeutralForeground1,
    backgroundColor: tokens.colorNeutralBackground1,
    font: 'inherit',
} as const;

const useStyles = makeStyles({
    card: {
        maxWidth: '640px',
        overflowWrap: 'anywhere',
        '&[inert]': { opacity: 0.6 },
        '& a': { color: tokens.colorBrandForegroundLink },
        '& table': { borderCollapse: 'collapse' },
        '& .ac-pushButton, & .ac-pushButton-disabled': {
            padding: '5px 12px',
            border: `1px solid ${tokens.colorNeutralStroke1}`,
            borderRadius: tokens.borderRadiusMedium,
            color: tokens.colorNeutralForeground1,
            backgroundColor: tokens.colorNeutralBackground1,
            fontFamily: tokens.fontFamilyBase,
            fontSize: tokens.fontSizeBase300,
            fontWeight: tokens.fontWeightSemibold,
            cursor: 'pointer',
        },
        '& .ac-pushButton:hover': { backgroundColor: tokens.colorNeutralBackground1Hover },
        '& .ac-pushButton:focus-visible': { outline: `2px solid ${tokens.colorStrokeFocus2}`, outlineOffset: '1px' },
        '& .ac-pushButton.style-positive': {
            border: '1px solid transparent',
            color: tokens.colorNeutralForegroundOnBrand,
            backgroundColor: tokens.colorBrandBackground,
        },
        '& .ac-pushButton.style-positive:hover': { backgroundColor: tokens.colorBrandBackgroundHover },
        '& .ac-pushButton.style-destructive': { color: tokens.colorPaletteRedForeground1 },
        '& .ac-pushButton-disabled': {
            border: `1px solid ${tokens.colorNeutralStrokeDisabled}`,
            color: tokens.colorNeutralForegroundDisabled,
            backgroundColor: tokens.colorNeutralBackgroundDisabled,
            cursor: 'not-allowed',
        },
        '& .ac-selectable': { cursor: 'pointer' },
        '& .ac-textInput, & .ac-numberInput, & .ac-dateInput, & .ac-timeInput, & .ac-multichoiceInput': field,
        '& .ac-textInput:focus-visible, & .ac-multichoiceInput:focus-visible': {
            outline: `2px solid ${tokens.colorCompoundBrandStroke}`,
        },
        '& .ac-input-validation-failed': { border: `1px solid ${tokens.colorPaletteRedBorder2}` },
    },
});

type Props = {
    content: unknown;
    canAnswer: boolean;
    /** An answer is under way: nothing can be used, but what was entered stays, in case it has to be sent again. */
    isBusy: boolean;
    /** Takes the data of the action, with what was entered on the card. */
    onAnswer: (data: Record<string, unknown>) => void;
};

/** An Adaptive Card, drawn by the official renderer. */
export function AdaptiveCardView({ content, canAnswer, isBusy, onAnswer }: Props) {
    const styles = useStyles();
    const place = useRef<HTMLDivElement>(null);
    const answer = useRef(onAnswer);
    useEffect(() => {
        answer.current = onAnswer;
    }, [onAnswer]);

    useEffect(() => {
        const card = new AdaptiveCard();
        card.hostConfig = hostConfig;
        card.onExecuteAction = (action) => {
            if (action instanceof OpenUrlAction) {
                const address = webAddress(action.url);
                if (address !== undefined) {
                    window.open(address, '_blank', 'noopener,noreferrer');
                }
                return;
            }
            if (canAnswer && action instanceof ExecuteAction) {
                // the verb tells actions with the same data apart
                answer.current(action.verb ? { verb: action.verb, ...action.data } : { ...action.data });
            }
            if (canAnswer && action instanceof SubmitAction) {
                answer.current({ ...action.data });
            }
        };
        card.parse(safeCard(content, canAnswer));
        place.current?.replaceChildren(card.render() ?? 'This card cannot be shown.');
    }, [content, canAnswer]);

    return <div ref={place} className={styles.card} inert={isBusy} />;
}
