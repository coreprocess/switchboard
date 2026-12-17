import { Button, makeStyles, Spinner } from '@fluentui/react-components';
import { answer } from '@this/switchboard-api/client.ts';
import type { Identity } from '@this/switchboard-api/types.ts';
import { type ReactNode, useEffect, useState } from 'react';
import { api, setTokenSource } from '../api.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { SignInContext } from './SignInContext.ts';
import { identify, type SignIn, startSignIn } from './signIn.ts';

const useStyles = makeStyles({
    page: { height: '100%', display: 'grid', placeContent: 'center', justifyItems: 'center', gap: '16px' },
    actions: { display: 'flex', gap: '8px' },
});

/** Empty until something is known, and while the browser is on its way to the sign-in page. */
type State = { signIn?: SignIn; identity?: Identity; error?: unknown };

/** Finds out who is in front of the screen before anything else is loaded. */
async function enter(): Promise<State> {
    let signIn: SignIn | undefined;
    try {
        signIn = await startSignIn(await answer(api.GET('/v1/sign_in_config')));
        if (signIn === undefined) {
            return {};
        }
        setTokenSource(signIn.accessToken);
        return { signIn, identity: await identify(signIn, () => answer(api.GET('/v1/me'))) };
    } catch (error) {
        return { signIn, error };
    }
}

// once per page, not per mount: the answer in the address can be redeemed only once
const entered = enter();

export function SignInGate({ children }: { children: ReactNode }) {
    const styles = useStyles();
    const [{ signIn, identity, error }, setState] = useState<State>({});

    useEffect(() => {
        entered.then(setState);
    }, []);

    if (signIn !== undefined && identity !== undefined) {
        return <SignInContext value={{ signIn, identity }}>{children}</SignInContext>;
    }
    return (
        <main className={styles.page}>
            {error === undefined ? (
                <Spinner label="Signing in" />
            ) : (
                <>
                    <ErrorMessage error={error} title="You could not be signed in" />
                    <div className={styles.actions}>
                        <Button onClick={() => window.location.assign('/')}>Try again</Button>
                        {signIn !== undefined && !signIn.isOpen && (
                            <Button onClick={() => signIn.switchAccount()}>Use another account</Button>
                        )}
                    </div>
                </>
            )}
        </main>
    );
}
