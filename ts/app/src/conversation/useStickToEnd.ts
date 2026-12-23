import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';

/** Whoever is this close to the end wants to see what comes next. */
const NEAR_END_PX = 80;

/**
 * Keeps a scrolling element at its end while `content` grows, unless the person scrolled up to read or the page began
 * elsewhere (`startsAtEnd`).
 */
export function useStickToEnd<T extends HTMLElement>(content: unknown, startsAtEnd: boolean) {
    const element = useRef<T>(null);
    const follows = useRef(startsAtEnd);
    const lastTop = useRef(0);
    const [isAtEnd, setIsAtEnd] = useState(startsAtEnd);

    const scrollToEnd = useCallback(() => {
        const { current } = element;
        if (current !== null) {
            current.scrollTop = current.scrollHeight;
        }
    }, []);

    useLayoutEffect(() => {
        if (content !== undefined && follows.current) {
            scrollToEnd();
        }
    }, [content, scrollToEnd]);

    // cards and pictures grow after they were placed, and what stands above and below the log takes room from it
    useEffect(() => {
        const { current } = element;
        if (current === null) {
            return undefined;
        }
        const observer = new ResizeObserver(() => follows.current && scrollToEnd());
        for (const observed of [current, ...current.children]) {
            observer.observe(observed);
        }
        return () => observer.disconnect();
    }, [scrollToEnd]);

    const onScroll = useCallback(() => {
        const { current } = element;
        if (current === null) {
            return;
        }
        const isNearEnd = current.scrollHeight - current.scrollTop - current.clientHeight < NEAR_END_PX;
        // the content may have grown since the element was moved to its end; only moving up is the person's wish
        const movedUp = current.scrollTop < lastTop.current;
        follows.current = isNearEnd || (follows.current && !movedUp);
        lastTop.current = current.scrollTop;
        setIsAtEnd(follows.current);
    }, []);

    return { element, onScroll, isAtEnd, scrollToEnd };
}
