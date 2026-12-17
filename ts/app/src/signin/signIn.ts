// Who uses the interface: somebody who signed in with Microsoft Entra ID, or, on a server for development, everybody.

import { SignInEndedError } from '@this/switchboard-api/error.ts';
import type { Identity, SignInConfig } from '@this/switchboard-api/types.ts';

export type SignIn = {
    isOpen: boolean;
    /** The person comes from the sign-in page right now. */
    isFresh: boolean;
    accessToken: () => Promise<string | undefined>;
    /** Goes to the sign-in page and comes back to this address. */
    signIn: () => Promise<void>;
    /** The same, with a choice of accounts. */
    switchAccount: () => Promise<void>;
    signOut: () => Promise<void>;
};

const nothing = async () => undefined;
const open: SignIn = {
    isOpen: true,
    isFresh: false,
    accessToken: nothing,
    signIn: nothing,
    switchAccount: nothing,
    signOut: nothing,
};

/** The sign-in of this installation; nobody when the browser is on its way to the sign-in page. */
export async function startSignIn(config: SignInConfig): Promise<SignIn | undefined> {
    if (config.type === 'open') {
        return open;
    }
    const { startEntraSignIn } = await import('./entra.ts');
    return startEntraSignIn(config);
}

/**
 * Asks the server who signed in; nobody when the browser is on its way to the sign-in page. A browser tab remembers the
 * account for longer than the sign-in lasts. Whoever just came from the sign-in page is not sent there again: that
 * would never end.
 */
export async function identify(signIn: SignIn, me: () => Promise<Identity>): Promise<Identity | undefined> {
    try {
        return await me();
    } catch (error) {
        if (!(error instanceof SignInEndedError) || signIn.isFresh) {
            throw error;
        }
        await signIn.signIn();
        return undefined;
    }
}
