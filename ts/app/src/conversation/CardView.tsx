import { makeStyles, mergeClasses, Spinner, tokens } from '@fluentui/react-components';
import { useMutation } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import { lazy, Suspense } from 'react';
import { api } from '../api.ts';
import { cardAnswer } from '../cards/cardAnswer.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { useAgentId } from './AgentContext.ts';
import type { CardState } from './conversation.ts';

/** The renderer is large, and few conversations have cards. */
const AdaptiveCardView = lazy(async () => ({
    default: (await import('../cards/AdaptiveCardView.tsx')).AdaptiveCardView,
}));

const useStyles = makeStyles({
    frame: {
        display: 'flex',
        flexDirection: 'column',
        gap: '8px',
        alignSelf: 'flex-start',
        maxWidth: '100%',
        boxSizing: 'border-box',
        padding: '4px 4px 12px',
        border: `1px solid ${tokens.colorNeutralStroke2}`,
        borderRadius: tokens.borderRadiusXLarge,
        backgroundColor: tokens.colorNeutralBackground1,
    },
    foot: { padding: '0 12px' },
    entered: { whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' },
});

type Props = { id: string; card: CardState; canWrite: boolean };

/** Who answered, which button they chose and what they entered. */
function Answer({ content, answer: { by, data } }: { content: unknown; answer: NonNullable<CardState['answer']> }) {
    const styles = useStyles();
    const { small } = useLayoutStyles();
    const { button, entered } = cardAnswer(content, data);
    return (
        <div className={mergeClasses(small, styles.foot)}>
            Answered by {by}
            {button !== undefined && `: ${button}`}
            {entered.map(({ name, value }, index) => (
                <div key={`${index}-${name}`} className={styles.entered}>
                    {name}: {value}
                </div>
            ))}
        </div>
    );
}

/** A card the agent placed in its conversation. The first answer counts, until the agent changes the card. */
export function CardView({ id, card, canWrite }: Props) {
    const styles = useStyles();
    const agentId = useAgentId();
    const click = useMutation({
        mutationFn: (data: Record<string, unknown>) => {
            const params = { path: { id: agentId, card_id: id } };
            return answer(
                api.POST('/v1/agents/{id}/cards/{card_id}/click', { params, body: { version: card.version, data } })
            );
        },
    });
    const canAnswer = canWrite && card.answer === undefined;
    return (
        <section className={styles.frame} aria-label="Card">
            <Suspense fallback={<Spinner size="tiny" />}>
                <AdaptiveCardView
                    content={card.content}
                    canAnswer={canAnswer}
                    isBusy={canAnswer && (click.isPending || click.isSuccess)}
                    onAnswer={click.mutate}
                />
            </Suspense>
            {card.answer !== undefined && <Answer content={card.content} answer={card.answer} />}
            <ErrorMessage error={click.error} title="The answer did not count" />
        </section>
    );
}
