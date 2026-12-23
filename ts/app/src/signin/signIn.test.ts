import { ApiError, SignInEndedError } from '@this/switchboard-api/error.ts';
import type { Identity } from '@this/switchboard-api/types.ts';
import { expect, test, vi } from 'vitest';
import { identify, startSignIn } from './signIn.ts';

const ADA: Identity = { id: 'ada', name: 'Ada', role: 'user' };

async function person(isFresh: boolean) {
    const open = await startSignIn({ type: 'open' });
    if (open === undefined) {
        throw new Error('An open server lets everyone in.');
    }
    return { ...open, isFresh, signIn: vi.fn(async () => undefined) };
}

const refuse = (error: Error) => async () => {
    throw error;
};

test('whoever is signed in is known without signing in again', async () => {
    const signIn = await person(false);
    expect(await identify(signIn, async () => ADA)).toEqual(ADA);
    expect(signIn.signIn).not.toHaveBeenCalled();
});

test('a sign-in that ended while the tab was open is renewed, but only once', async () => {
    const returning = await person(false);
    expect(await identify(returning, refuse(new SignInEndedError()))).toBeUndefined();
    expect(returning.signIn).toHaveBeenCalledOnce();
    const refused = await person(false);
    expect(await identify(refused, refuse(new ApiError(401, 'The token has expired.')))).toBeUndefined();
    expect(refused.signIn).toHaveBeenCalledOnce();
    const fresh = await person(true);
    await expect(identify(fresh, refuse(new SignInEndedError()))).rejects.toThrow(SignInEndedError);
    expect(fresh.signIn).not.toHaveBeenCalled();
});

test('signing in again does not help an account that is refused', async () => {
    const signIn = await person(false);
    const refused = new ApiError(403, 'You have no role.');
    await expect(identify(signIn, refuse(refused))).rejects.toBe(refused);
    expect(signIn.signIn).not.toHaveBeenCalled();
});
