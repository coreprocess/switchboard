// Signing in with Microsoft Entra ID: authorization code flow with PKCE in the whole window, tokens in
// `sessionStorage`.

import {
    AuthError,
    BrowserCacheLocation,
    CacheLookupPolicy,
    InteractionRequiredAuthError,
    PublicClientApplication,
} from '@azure/msal-browser';
import { SignInEndedError } from '@this/switchboard-api/error.ts';
import type { SignInConfig } from '@this/switchboard-api/types.ts';
import type { SignIn } from './signIn.ts';

type EntraConfig = Extract<SignInConfig, { type: 'entra' }>;

/** Nobody when the browser is on its way to the sign-in page. */
export async function startEntraSignIn(config: EntraConfig): Promise<SignIn | undefined> {
    const scopes = [config.scope];
    const msal = new PublicClientApplication({
        auth: {
            clientId: config.client_id,
            authority: `https://login.microsoftonline.com/${config.tenant_id}`,
            // exactly as registered, with the slash
            redirectUri: `${window.location.origin}/`,
            postLogoutRedirectUri: `${window.location.origin}/`,
        },
        cache: { cacheLocation: BrowserCacheLocation.SessionStorage },
    });
    await msal.initialize();
    const returned = await msal.handleRedirectPromise();
    const account = returned?.account ?? msal.getActiveAccount() ?? msal.getAllAccounts()[0];
    if (account === undefined) {
        await msal.loginRedirect({ scopes });
        return undefined;
    }
    msal.setActiveAccount(account);

    const accessToken = async () => {
        try {
            const result = await msal.acquireTokenSilent({
                scopes,
                account,
                // no hidden frame: when the refresh token has ended, the person signs in again
                cacheLookupPolicy: CacheLookupPolicy.AccessTokenAndRefreshToken,
            });
            return result.accessToken;
        } catch (error) {
            throw isEnded(error) ? new SignInEndedError() : error;
        }
    };
    return {
        isOpen: false,
        isFresh: returned !== null,
        accessToken,
        signIn: () => msal.acquireTokenRedirect({ scopes, account }),
        switchAccount: () => msal.loginRedirect({ scopes, prompt: 'select_account' }),
        signOut: () => msal.logoutRedirect({ account }),
    };
}

/** A refresh token of a web app ends after a day; Entra ID then answers with `invalid_grant`. */
function isEnded(error: unknown) {
    const isRefused = error instanceof AuthError && error.errorCode === 'invalid_grant';
    return isRefused || error instanceof InteractionRequiredAuthError;
}
