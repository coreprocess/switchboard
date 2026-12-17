import { useCallback, useLayoutEffect, useRef, useState } from 'react';

/** Whoever is this close to the end wants to see what comes next. */
const NEAR_END_PX = 80;

/** Keeps a scrolling element at its end while `content` grows, unless the person scrolled up to read. */
export function useStickToEnd<T extends HTMLElement>(content: unknown) {
    const element = useRef<T>(null);
    const follows = useRef(true);
    const [isAtEnd, setIsAtEnd] = useState(true);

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

    const onScroll = useCallback(() => {
        const { current } = element;
        if (current !== null) {
            follows.current = current.scrollHeight - current.scrollTop - current.clientHeight < NEAR_END_PX;
            setIsAtEnd(follows.current);
        }
    }, []);

    return { element, onScroll, isAtEnd, scrollToEnd };
}
