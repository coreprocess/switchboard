import { expect, test } from 'vitest';
import { safeCard } from './safeCard.ts';

const PIXEL = 'data:image/png;base64,AAAA';
const card = (...body: unknown[]) => ({ type: 'AdaptiveCard', version: '1.5', body });

test('pictures from elsewhere become links, embedded ones stay', () => {
    const embedded = { type: 'Image', url: PIXEL };
    const { body } = safeCard(
        card({ type: 'Image', url: 'https://example.com/a.png?x=1', altText: 'A [chart]' }, embedded),
        true
    );
    expect(body).toEqual([
        { type: 'TextBlock', wrap: true, text: '[A chart](<https://example.com/a.png?x=1>)' },
        embedded,
    ]);
});

test('nothing is left that loads by itself, however deep it is', () => {
    const remote = 'https://example.com/a.png';
    const made = safeCard(
        {
            ...card({
                type: 'ColumnSet',
                columns: [
                    {
                        type: 'Column',
                        backgroundImage: { url: remote },
                        items: [
                            { type: 'ImageSet', images: [{ type: 'Image', url: remote }] },
                            { type: 'Media', poster: remote, sources: [{ url: remote }] },
                            {
                                type: 'Carousel',
                                pages: [{ type: 'CarouselPage', items: [{ type: 'Image', url: remote }] }],
                            },
                        ],
                    },
                ],
            }),
            backgroundImage: remote,
            refresh: { action: { type: 'Action.Execute' } },
            actions: [{ type: 'Action.Submit', title: 'Go', iconUrl: remote, data: { iconUrl: remote } }],
        },
        true
    );
    expect(made).not.toHaveProperty('backgroundImage');
    expect(made).not.toHaveProperty('refresh');
    expect(made.actions).toEqual([{ type: 'Action.Submit', title: 'Go', data: { iconUrl: remote } }]);
    const text = JSON.stringify(made.body);
    expect(text).not.toMatch(/"(url|poster|backgroundImage)"/);
    expect(text.match(/\[Picture\]/g)).toHaveLength(2);
});

test('only addresses of the web can be opened', () => {
    const open = (url: string) => ({ type: 'Action.OpenUrl', url });
    const made = safeCard({ ...card(), actions: [open('javascript:alert(1)'), open('https://example.com/')] }, true);
    expect(made.actions).toEqual([open('https://example.com/')]);
    const link = safeCard(card({ type: 'Container', selectAction: open('file:///etc/hosts'), items: [] }), true);
    expect(link.body).toEqual([{ type: 'Container', items: [] }]);
    const picture = safeCard(card({ type: 'Image', url: 'javascript:alert(1)' }), true);
    expect(picture.body).toEqual([{ type: 'TextBlock', wrap: true, text: 'Picture' }]);
});

test('a card that takes no answer has its buttons off', () => {
    const actions = [
        { type: 'Action.Submit', title: 'Yes' },
        { type: 'Action.ShowCard', card: { type: 'AdaptiveCard' } },
    ];
    const made = safeCard({ ...card(), actions }, false);
    expect(made.actions).toEqual([{ ...actions[0], isEnabled: false }, actions[1]]);
    expect(safeCard({ ...card(), actions }, true).actions).toEqual(actions);
});

test('what is no card at all shows nothing', () => {
    expect(safeCard('text', true)).toEqual({ version: '1.6' });
});
