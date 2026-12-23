// Prepares an Adaptive Card for the browser. An agent wrote the card, perhaps after reading something hostile: nothing
// on it may load by itself, because the address of a picture can tell others what the agent knows.

import { webAddress } from '../ui/webAddress.ts';

type Fields = Record<string, unknown>;

/** The newest version the renderer knows. A card that asks for more would show nothing but its fallback. */
const VERSION = '1.6';
/** Decoration that is loaded from an address. */
const PICTURES = new Set(['backgroundImage', 'iconUrl', 'poster']);
/** What asks a server for something without a click. */
const REMOVED = new Set(['refresh', 'authentication']);
const ANSWERS = new Set(['Action.Submit', 'Action.Execute']);

export function isFields(value: unknown): value is Fields {
    return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function isEmbedded(address: unknown): boolean {
    return typeof address === 'string' && /^data:image\//i.test(address);
}

/** A link in place of what would be loaded. */
function linkTo(address: unknown, name: unknown): Fields {
    const label = typeof name === 'string' && name.trim() !== '' ? name.replace(/[[\]\\]/g, '') : 'Picture';
    const url = webAddress(address);
    return { type: 'TextBlock', wrap: true, text: url === undefined ? label : `[${label}](<${url}>)` };
}

function itemsOf(value: unknown): unknown[] {
    return Array.isArray(value) ? value : [];
}

/** The same card without anything that loads by itself. While nobody can answer it, its buttons are off. */
export function safeCard(content: unknown, canAnswer: boolean): Fields {
    const made = isFields(content) ? make(content, canAnswer) : undefined;
    return { ...made, version: VERSION };
}

function make(element: Fields, canAnswer: boolean): Fields | undefined {
    switch (element.type) {
        case 'Image':
            if (!isEmbedded(element.url)) {
                return linkTo(element.url, element.altText);
            }
            break;
        case 'Media': {
            const links = itemsOf(element.sources).filter(isFields);
            const items = links.map(({ url }) => linkTo(url, element.altText ?? 'Recording'));
            return { type: 'Container', items };
        }
        case 'ImageSet':
            // a picture that became a link has no place in a set of pictures
            return make({ type: 'Container', items: element.images }, canAnswer);
        case 'Carousel':
            // everything at once, so that nothing moves and nothing is overlooked
            return make({ type: 'Container', items: element.pages }, canAnswer);
        case 'CarouselPage':
            return make({ ...element, type: 'Container', separator: true }, canAnswer);
        case 'Action.OpenUrl':
            if (webAddress(element.url) === undefined) {
                return undefined;
            }
            break;
    }
    const made: Fields = {};
    for (const [name, value] of Object.entries(element)) {
        if (REMOVED.has(name) || (PICTURES.has(name) && !isEmbedded(isFields(value) ? value.url : value))) {
            continue;
        }
        // what an action sends back is not part of the card
        const part = name === 'data' ? value : makePart(value, canAnswer);
        if (part !== undefined) {
            made[name] = part;
        }
    }
    if (!canAnswer && typeof element.type === 'string' && ANSWERS.has(element.type)) {
        made.isEnabled = false;
    }
    return made;
}

function makePart(value: unknown, canAnswer: boolean): unknown {
    if (Array.isArray(value)) {
        return value.map((item) => makePart(item, canAnswer)).filter((item) => item !== undefined);
    }
    return isFields(value) ? make(value, canAnswer) : value;
}
