import { expect, test } from 'vitest';
import { isLastRight, withRight } from './rights.ts';

test('writing to all sessions comes with reading them', () => {
    expect(withRight({ run: true }, 'continue_all', true)).toEqual({ run: true, read_all: true, continue_all: true });
    const both = { read_all: true, continue_all: true, configure: true };
    expect(withRight(both, 'read_all', false)).toEqual({ read_all: false, continue_all: false, configure: true });
    expect(withRight(both, 'continue_all', false)).toEqual({ read_all: true, continue_all: false, configure: true });
    expect(withRight({ run: true }, 'configure', true)).toEqual({ run: true, configure: true });
});

test('the last right of a member is not taken away', () => {
    expect(isLastRight({ run: true }, 'run')).toBe(true);
    expect(isLastRight({ run: true, configure: false }, 'run')).toBe(true);
    expect(isLastRight({ run: true, configure: true }, 'run')).toBe(false);
    expect(isLastRight({ run: true }, 'configure')).toBe(false);
});
