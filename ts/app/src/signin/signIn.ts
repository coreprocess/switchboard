// Who uses the interface: somebody who signed in with Microsoft Entra ID, or, on a server for development, everybody.

import type { SignInConfig } from '@this/switchboard-api/types.ts';

export type SignIn = {
    isOpen: boolean;
    accessToken: () => Promise<string | undefined>;
    /** Goes to the sign-in page and comes back to this address. */
    signIn: () => Promise<void>;
    signOut: () => Promise<void>;
};

const nothing = async () => undefined;
const open: SignIn = { isOpen: true, accessToken: nothing, signIn: nothing, signOut: nothing };

/** The sign-in of this installation; nobody when the browser is on its way to the sign-in page. */
export async function startSignIn(config: SignInConfig): Promise<SignIn | undefined> {
    if (config.type === 'open') {
        return open;
    }
    const { startEntraSignIn } = await import('./entra.ts');
    return startEntraSignIn(config);
}

/** Leaving the page now would lose what the person is writing, so they decide when to sign in again. */
export class SignInEndedError extends Error {
    constructor() {
        super('Your sign-in has ended.');
        this.name = 'SignInEndedError';
    }
}
